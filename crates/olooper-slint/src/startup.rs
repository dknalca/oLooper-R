use crate::AppWindow;
use slint::{ComponentHandle, Timer};
use std::time::Duration;

const QUOTES: &[(&str, &str)] = &[
    ("Hay una cantidad infinita de sonidos. Cualquier sonido que esté grabado, puedes scratcharlo.", "DJ Qbert · Red Bull Music Academy Daily"),
    ("Para mí, el plato es el instrumento del futuro.", "Mix Master Mike · Bona Fide Mag"),
    ("Para algunos era el skate, para otros el graffiti o el deporte. Para mí era el scratch.", "Kid Koala · Hip Hop Core"),
    ("La esencia del turntablism para mí es manipular el sonido de maneras inesperadas. Esa es la magia.", "DJ Woody · Something You Said"),
    ("Siempre le decía a la gente: ‘Este es mi instrumento, esto es lo que yo toco’.", "Grandmaster Flash · Sneaker Freaker"),
];

#[cfg(target_os = "windows")]
fn reduced_motion() -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, value: *mut i32, flags: u32) -> i32;
    }
    let mut enabled = 1;
    // SPI_GETCLIENTAREAANIMATION asks Windows whether UI animations are enabled.
    unsafe { SystemParametersInfoW(0x1042, 0, &mut enabled, 0) != 0 && enabled == 0 }
}

#[cfg(not(target_os = "windows"))]
fn reduced_motion() -> bool {
    false
}

fn stage_after(app: &AppWindow, delay: Duration, stage: i32) {
    let weak = app.as_weak();
    Timer::single_shot(delay, move || {
        if let Some(app) = weak.upgrade() {
            if app.get_intro_stage() != 0 {
                app.set_intro_stage(stage);
            }
        }
    });
}

pub fn start(app: &AppWindow) {
    let (quote, attribution) = QUOTES[rand::random_range(0..QUOTES.len())];
    let reduced = reduced_motion();
    app.set_intro_quote(quote.into());
    app.set_intro_attribution(attribution.into());
    app.set_intro_reduced_motion(reduced);
    app.set_intro_stage(1);
    let (travel, fade, finish) = if reduced {
        (100, 250, 400)
    } else {
        (350, 850, 1100)
    };
    stage_after(app, Duration::from_millis(travel), 2);
    stage_after(app, Duration::from_millis(fade), 3);
    stage_after(app, Duration::from_millis(finish), 0);
}

#[cfg(test)]
mod tests {
    #[test]
    fn quotes_include_attribution() {
        assert!(!super::QUOTES.is_empty());
        assert!(super::QUOTES.iter().all(|(quote, attribution)| {
            !quote.trim().is_empty() && !attribution.trim().is_empty()
        }));
    }
}
