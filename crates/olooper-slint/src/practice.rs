use crate::{settings, PracticeDay, PracticeStatsWindow, Update, UpdateSender};
use chrono::{DateTime, Days, Local, NaiveDate, TimeZone};
use olooper_core::practice_history::History;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::mpsc::{self, RecvTimeoutError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_secs(1);
const SAVE_INTERVAL: Duration = Duration::from_secs(15);
const MINIMUM_STREAK_MILLIS: i64 = 60_000;

pub enum Command {
    Playing(bool),
    Enable(bool),
    Clear,
    View { days: u32, example: bool },
    Shutdown,
}

pub struct Worker {
    pub send: mpsc::Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn spawn(updates: UpdateSender) -> std::io::Result<Self> {
        let (send, receive) = mpsc::channel();
        let path = settings::directory().map(|directory| directory.join("practice.sqlite"));
        let thread = thread::Builder::new()
            .name("olooper-practice".into())
            .spawn(move || run(path, receive, updates))?;
        Ok(Self {
            send,
            thread: Some(thread),
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.send.send(Command::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Debug)]
pub struct View {
    pub values: Vec<(String, u64)>,
    previous_total: u64,
}

pub fn show_view(window: &PracticeStatsWindow, view: View) {
    let time = |millis: u64| {
        let seconds = millis / 1_000;
        if millis > 0 && seconds == 0 {
            "< 1 s".into()
        } else if seconds >= 3_600 {
            format!("{} h {:02} min", seconds / 3_600, seconds / 60 % 60)
        } else {
            format!("{} min {:02} s", seconds / 60, seconds % 60)
        }
    };
    let total: u64 = view.values.iter().map(|(_, millis)| millis).sum();
    let active = view.values.iter().filter(|(_, millis)| *millis > 0).count() as u64;
    let best = view.values.iter().max_by_key(|(_, millis)| *millis);
    let maximum = best.map_or(0, |(_, millis)| *millis);
    let minutes_per_step = maximum.div_ceil(180_000).max(1);
    let step = if minutes_per_step > 5 {
        minutes_per_step.div_ceil(5) * 5
    } else {
        minutes_per_step
    };
    let ceiling = step * 180_000;
    window.set_total(time(total).into());
    window.set_active_days(format!("{active} de {}", view.values.len()).into());
    window.set_average(if active > 0 {
        time(total / active).into()
    } else {
        "".into()
    });
    window.set_scale_step(if active == 0 { 0 } else { step as i32 });
    window.set_activity_fraction(active as f32 / view.values.len().max(1) as f32);
    window.set_best_day(match best {
        Some((date, millis)) if *millis > 0 => {
            format!("Día con más práctica: {date} · {}", time(*millis)).into()
        }
        _ => "".into(),
    });
    window.set_comparison(match total.cmp(&view.previous_total) {
        std::cmp::Ordering::Greater if view.previous_total == 0 => {
            "Sin práctica en el periodo anterior".into()
        }
        std::cmp::Ordering::Equal if total == 0 => "".into(),
        std::cmp::Ordering::Equal => "Mismo tiempo que en el periodo anterior".into(),
        ordering => {
            let direction = if ordering.is_gt() { "más" } else { "menos" };
            format!(
                "{} {direction} que en el periodo anterior",
                time(total.abs_diff(view.previous_total))
            )
            .into()
        }
    });
    let entries: Vec<_> = view
        .values
        .into_iter()
        .map(|(date, millis)| PracticeDay {
            date: date.into(),
            duration: time(millis).into(),
            fraction: millis as f32 / ceiling as f32,
        })
        .collect();
    window.set_entries(slint::ModelRc::new(slint::VecModel::from(entries)));
    window.set_message(if active == 0 {
        "Todavía no hay práctica registrada en este periodo.".into()
    } else {
        "Selecciona una barra para ver el tiempo de ese día.".into()
    });
}

fn date_at(zone: &impl TimeZone, millis: i64) -> NaiveDate {
    zone.timestamp_millis_opt(millis)
        .single()
        .unwrap()
        .date_naive()
}

fn record_interval(
    pending: &mut BTreeMap<String, u64>,
    zone: &impl TimeZone,
    end: i64,
    millis: u64,
) {
    let start = end - millis as i64;
    if start == end {
        return;
    }
    let first = date_at(zone, start);
    let last = date_at(zone, end - 1);
    if first == last {
        *pending.entry(first.to_string()).or_default() += millis;
    } else {
        // A sample spans at most two seconds. Find the civil-date boundary
        // without assuming that midnight has a unique local representation.
        let (mut low, mut high) = (start, end);
        while high - low > 1 {
            let mid = low + (high - low) / 2;
            if date_at(zone, mid) == first {
                low = mid;
            } else {
                high = mid;
            }
        }
        *pending.entry(first.to_string()).or_default() += (high - start) as u64;
        *pending.entry(last.to_string()).or_default() += (end - high) as u64;
    }
}

fn view(
    history: Option<&History>,
    today: NaiveDate,
    days: u32,
    example: bool,
) -> Result<View, String> {
    let first = today - Days::new(u64::from(days - 1));
    let previous_first = first - Days::new(u64::from(days));
    let totals = if example {
        BTreeMap::new()
    } else {
        history
            .ok_or("El historial no está disponible.")?
            .read(&previous_first.to_string(), &today.to_string())
            .map_err(|error| error.to_string())?
    };
    let sample = [
        0, 12, 24, 0, 36, 18, 54, 25, 0, 41, 12, 0, 32, 63, 18, 0, 27,
    ];
    let millis_for = |date: NaiveDate| {
        if example {
            let age = today.signed_duration_since(date).num_days() as usize;
            sample[age % sample.len()] * 60_000
        } else {
            totals.get(&date.to_string()).copied().unwrap_or_default()
        }
    };
    let previous_total = (0..days)
        .map(|offset| millis_for(previous_first + Days::new(u64::from(offset))))
        .sum();
    let values = (0..days)
        .map(|offset| {
            let date = first + Days::new(u64::from(offset));
            (date.format("%d/%m").to_string(), millis_for(date))
        })
        .collect();
    Ok(View {
        values,
        previous_total,
    })
}

fn run(path: Option<PathBuf>, receiver: mpsc::Receiver<Command>, updates: UpdateSender) {
    let opened = (|| {
        let path = path.ok_or("No se encuentra el directorio de preferencias.")?;
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|error| error.to_string())?;
        let history = History::open(&path).map_err(|error| error.to_string())?;
        let enabled = history.enabled().map_err(|error| error.to_string())?;
        Ok::<_, String>((history, enabled))
    })();
    let (mut history, mut enabled, error) = match opened {
        Ok((history, enabled)) => (Some(history), enabled, None),
        Err(error) => (None, false, Some(error)),
    };
    let _ = updates.send(Update::PracticeSettings(enabled, history.is_some(), error));
    let mut playing = false;
    let mut pending = BTreeMap::new();
    let mut last = Instant::now();
    let mut last_save = last;
    let mut streak_date = None;
    let mut shown_streak = None;
    loop {
        if let Some(store) = &history {
            let today = Local::now().date_naive();
            if streak_date != Some(today) {
                if let Ok(days) = store.streak(&today.to_string(), MINIMUM_STREAK_MILLIS) {
                    if shown_streak != Some(days) {
                        let _ = updates.send(Update::PracticeStreak(days));
                        shown_streak = Some(days);
                    }
                    streak_date = Some(today);
                }
            }
        }
        let command = if playing && enabled || !pending.is_empty() {
            receiver.recv_timeout(TICK)
        } else if history.is_some() {
            // Age the streak across midnight even when the player is idle.
            receiver.recv_timeout(Duration::from_secs(60))
        } else {
            receiver.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        let now = Instant::now();
        let gap = now.duration_since(last);
        if playing && enabled && gap <= TICK * 2 {
            let wall: DateTime<Local> = Local::now();
            record_interval(
                &mut pending,
                &Local,
                wall.timestamp_millis(),
                gap.as_millis() as u64,
            );
        }
        last = now;
        let stopping = matches!(
            &command,
            Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected)
        );
        let flush = stopping
            || now.duration_since(last_save) >= SAVE_INTERVAL
            || matches!(
                &command,
                Ok(Command::View { example: false, .. }
                    | Command::Playing(false)
                    | Command::Enable(false))
            );
        if flush && !pending.is_empty() && !matches!(&command, Ok(Command::Clear)) {
            let store = history
                .as_mut()
                .expect("only an open store records practice");
            match store.add(&pending) {
                Ok(()) => {
                    pending.clear();
                    streak_date = None;
                }
                Err(error) => {
                    let _ = updates.send(Update::PracticeSettings(
                        enabled,
                        true,
                        Some(error.to_string()),
                    ));
                }
            }
            last_save = now;
        }
        if stopping {
            break;
        }
        match command {
            Ok(Command::Playing(value)) => playing = value,
            Ok(Command::Enable(value)) => {
                if let Some(store) = &history {
                    let error = store
                        .set_enabled(value)
                        .err()
                        .map(|error| error.to_string());
                    if error.is_none() {
                        enabled = value;
                    }
                    let _ = updates.send(Update::PracticeSettings(enabled, true, error));
                }
            }
            Ok(Command::Clear) => {
                if let Some(store) = &history {
                    let error = store.clear().err().map(|error| error.to_string());
                    if error.is_none() {
                        pending.clear();
                        streak_date = None;
                    }
                    let _ = updates.send(Update::PracticeCleared(error));
                }
            }
            Ok(Command::View { days, example }) => {
                let result = view(history.as_ref(), Local::now().date_naive(), days, example);
                let _ = updates.send(Update::PracticeView(days, example, result));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    #[test]
    fn splits_at_local_midnight_and_keeps_milliseconds() {
        let zone = FixedOffset::east_opt(3600).unwrap();
        let end = zone
            .with_ymd_and_hms(2027, 1, 2, 0, 0, 1)
            .unwrap()
            .timestamp_millis();
        let mut totals = BTreeMap::new();
        record_interval(&mut totals, &zone, end, 1500);
        assert_eq!(totals["2027-01-01"], 500);
        assert_eq!(totals["2027-01-02"], 1000);
    }

    #[test]
    fn example_is_available_without_a_store() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let example = view(None, today, 7, true).unwrap();
        assert_eq!(example.values[0].0, "27/12");
        assert!(example.values.iter().any(|(_, millis)| *millis > 0));
        assert!(view(None, today, 7, false).is_err());
    }

    #[test]
    fn comparison_uses_only_the_immediately_preceding_period() {
        let mut history = History::open(std::path::Path::new(":memory:")).unwrap();
        history
            .add(&BTreeMap::from([
                ("2026-12-24".into(), 900_000),
                ("2026-12-25".into(), 60_000),
                ("2026-12-31".into(), 120_000),
                ("2027-01-01".into(), 180_000),
                ("2027-01-07".into(), 240_000),
                ("2027-01-08".into(), 900_000),
            ]))
            .unwrap();
        let today = NaiveDate::from_ymd_opt(2027, 1, 7).unwrap();
        let current = view(Some(&history), today, 7, false).unwrap();
        assert_eq!(current.previous_total, 180_000);
        assert_eq!(
            current.values.iter().map(|(_, millis)| millis).sum::<u64>(),
            420_000
        );
    }

    #[test]
    fn example_chart_renders_with_synthetic_data() {
        use slint::{
            platform::{
                software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
                Key, Platform, PointerEventButton, WindowAdapter, WindowEvent,
            },
            ComponentHandle, LogicalPosition, Model, PhysicalSize, Rgb8Pixel, SharedPixelBuffer,
        };
        use std::rc::Rc;

        struct TestPlatform(Rc<MinimalSoftwareWindow>);
        impl Platform for TestPlatform {
            fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
                Ok(self.0.clone())
            }
        }

        let surface = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        assert!(slint::platform::set_platform(Box::new(TestPlatform(surface.clone()))).is_ok());
        let window = PracticeStatsWindow::new().unwrap();
        window.set_example(true);
        window.set_days(30);
        let example = view(None, NaiveDate::from_ymd_opt(2027, 1, 1).unwrap(), 30, true).unwrap();
        show_view(&window, example);
        assert_eq!(window.get_entries().row_count(), 30);
        assert_eq!(window.get_total().as_str(), "10 h 16 min");
        assert_eq!(window.get_active_days().as_str(), "21 de 30");
        assert_eq!(window.get_average().as_str(), "29 min 20 s");
        assert!(window.get_best_day().contains("1 h 03 min"));
        assert_eq!(window.get_scale_step(), 25);
        window.show().unwrap();

        const WIDTH: u32 = 680;
        const HEIGHT: u32 = 430;
        surface.set_size(PhysicalSize::new(WIDTH, HEIGHT));
        let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(WIDTH, HEIGHT);
        assert!(surface.draw_if_needed(|renderer| {
            renderer.render(pixels.make_mut_slice(), WIDTH as usize);
        }));
        let bars = &pixels.as_slice()[205 * WIDTH as usize..355 * WIDTH as usize];
        assert!(
            bars.iter()
                .filter(|pixel| pixel.b > 140 && pixel.r < 145)
                .count()
                > 2000
        );
        let position = LogicalPosition::new(84.0, 265.0);
        window.window().dispatch_event(WindowEvent::PointerPressed {
            position,
            button: PointerEventButton::Left,
        });
        window
            .window()
            .dispatch_event(WindowEvent::PointerReleased {
                position,
                button: PointerEventButton::Left,
            });
        assert_eq!(window.get_selected_day(), 0);
        window.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::RightArrow.into(),
        });
        assert_eq!(window.get_selected_day(), 1);
        if let Some(path) = std::env::var_os("OLOOPER_PRACTICE_PREVIEW") {
            let file = std::fs::File::create(path).unwrap();
            image::codecs::jpeg::JpegEncoder::new_with_quality(file, 95)
                .encode(
                    pixels.as_bytes(),
                    WIDTH,
                    HEIGHT,
                    image::ExtendedColorType::Rgb8,
                )
                .unwrap();
        }
    }
}
