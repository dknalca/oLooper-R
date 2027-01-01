use crate::{Command, Update, UpdateSender};
use olooper_core::midi::{self, MidiLedBinding, MidiManager, MidiMessage, MidiMessageKind};
use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
    path::PathBuf,
    sync::mpsc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

pub enum MidiCommand {
    Refresh,
    Connect(String),
    Disconnect,
    ConnectOutput(Option<String>),
    Learn(usize, usize),
    CancelLearn,
    Clear(usize, usize),
    ToggleEncoderReverse(usize),
    Import(PathBuf),
    Export(PathBuf),
}

type Bindings = HashMap<Key, Binding>;
type SavedBindings = HashMap<String, Bindings>;
type Key = (MidiMessageKind, u8, u8);
const REMOVED_STOP: usize = usize::MAX;
const LIBRARY_ENCODER: usize = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Binding {
    action: usize,
    reversed: bool,
}

impl Binding {
    fn new(action: usize) -> Self {
        Self {
            action,
            reversed: false,
        }
    }

    fn parse(
        action: usize,
        row: &serde_json::Value,
        kind: MidiMessageKind,
    ) -> Result<Self, String> {
        let reversed = match row.get("reversed") {
            None => false,
            Some(value) => value.as_bool().ok_or("Estado REV MIDI inválido.")?,
        };
        if reversed && (action != LIBRARY_ENCODER || kind != MidiMessageKind::Cc) {
            return Err("REV solo se admite para el encoder CC de biblioteca.".into());
        }
        Ok(Self { action, reversed })
    }
}

fn assign_slot(
    bindings: &mut Bindings,
    index: usize,
    slot: usize,
    key: Key,
) -> Result<Option<Key>, String> {
    let keys = action_keys(bindings, index);
    if slot > 1 || slot > keys.len() {
        return Err("Asigna primero el control 1.".into());
    }
    if let Some(&Binding { action: owner, .. }) = bindings.get(&key) {
        if owner != index {
            return Err(format!(
                "Control ya asignado a «{}». Bórralo allí antes de reasignarlo.",
                ACTION_LABELS[owner]
            ));
        }
        if keys.get(slot) != Some(&key) {
            return Err("Ese control ya está asignado a la otra columna.".into());
        }
        return Ok(None);
    }
    let old = keys.get(slot).copied();
    if let Some(old) = old {
        bindings.remove(&old);
    }
    bindings.insert(key, Binding::new(index));
    Ok(old)
}
const ACTION_IDS: [&str; 20] = [
    "play-pause",
    "toggle-favorite",
    "",
    "random-loop",
    "previous",
    "next",
    "cue-1",
    "cue-2",
    "cue-3",
    "cue-4",
    "volume-down",
    "volume-up",
    "clear-cue-2",
    "clear-cue-3",
    "clear-cue-4",
    "library-encoder",
    "library-up",
    "library-down",
    "library-intro",
    "library-back",
];
pub const ACTION_LABELS: [&str; 20] = [
    "Reproducir / pausar",
    "Añadir / quitar el loop de Favoritas",
    "Bucle",
    "Random",
    "Anterior",
    "Siguiente",
    "CUE 1",
    "CUE 2",
    "CUE 3",
    "CUE 4",
    "Volumen -5%",
    "Volumen +5%",
    "Borrar CUE 2",
    "Borrar CUE 3",
    "Borrar CUE 4",
    "Encoder de biblioteca (CC relativo)",
    "Biblioteca arriba",
    "Biblioteca abajo",
    "Biblioteca entrar",
    "Biblioteca volver",
];

fn saved_json(saved: &SavedBindings) -> serde_json::Value {
    let mut devices = serde_json::Map::new();
    for (id, bindings) in saved {
        let rows: Vec<_> = bindings
            .iter()
            .map(|(&(kind, channel, number), binding)| {
                serde_json::json!({
                    "kind": if kind == MidiMessageKind::Note { "note" } else { "cc" },
                    "channel": channel, "number": number, "action": binding.action,
                    "reversed": binding.reversed
                })
            })
            .collect();
        devices.insert(id.clone(), rows.into());
    }
    serde_json::json!({"version": 2, "devices": devices})
}

fn parse_saved(value: &serde_json::Value) -> Result<SavedBindings, String> {
    let version = value["version"].as_u64();
    if !matches!(version, Some(1 | 2)) {
        return Err("Versión de preferencias MIDI no compatible".into());
    }
    let devices = value["devices"]
        .as_object()
        .ok_or("Preferencias MIDI inválidas")?;
    if devices.len() > 128 {
        return Err("Demasiadas entradas MIDI guardadas".into());
    }
    let mut saved = SavedBindings::new();
    for (id, rows) in devices {
        if id.is_empty() || id.len() > 4096 {
            return Err("Identificador MIDI inválido".into());
        }
        let rows = rows
            .as_array()
            .filter(|r| r.len() <= ACTION_LABELS.len() * 2)
            .ok_or("Asignaciones MIDI inválidas")?;
        let mut bindings = Bindings::new();
        let mut actions = HashMap::<usize, usize>::new();
        for row in rows {
            let kind = match row["kind"].as_str() {
                Some("note") => MidiMessageKind::Note,
                Some("cc") => MidiMessageKind::Cc,
                _ => return Err("Tipo MIDI inválido".into()),
            };
            let channel = row["channel"]
                .as_u64()
                .filter(|n| (1..=16).contains(n))
                .ok_or("Canal MIDI inválido")? as u8;
            let number = row["number"]
                .as_u64()
                .filter(|n| *n <= 127)
                .ok_or("Control MIDI inválido")? as u8;
            let action = row["action"]
                .as_u64()
                .filter(|n| *n < ACTION_LABELS.len() as u64)
                .ok_or("Acción MIDI inválida")? as usize;
            // Version 1 used index 1 for Stop. Validate those rows, too,
            // but never reinterpret them as favorite controls.
            let count = actions.entry(action).or_default();
            *count += 1;
            let binding = Binding::parse(action, row, kind)?;
            if *count > 2 || bindings.insert((kind, channel, number), binding).is_some() {
                return Err("Asignación MIDI duplicada".into());
            }
        }
        if version == Some(1) {
            bindings.retain(|_, binding| binding.action != 1);
        }
        saved.insert(id.clone(), bindings);
    }
    Ok(saved)
}

fn save_bindings(
    manager: &MidiManager,
    bindings: &Bindings,
    saved: &mut SavedBindings,
    path: Option<&std::path::Path>,
    updates: &UpdateSender,
) {
    if let Some(input) = manager.connected_input() {
        saved.insert(input.id, bindings.clone());
        if let Some(path) = path {
            if let Err(error) = crate::settings::write(path, &saved_json(saved)) {
                let _ = updates.send(Update::MidiMessage(format!(
                    "No se pudieron guardar asignaciones MIDI: {error}"
                )));
            }
        }
    }
}

fn binding_label((kind, channel, number): (MidiMessageKind, u8, u8)) -> String {
    format!(
        "Canal {channel} · {} {number}",
        if kind == MidiMessageKind::Note {
            "Note"
        } else {
            "CC"
        }
    )
}

fn received_label(event: &MidiMessage, mapped: Option<usize>) -> String {
    let control = binding_label((event.kind, event.channel, event.number));
    let action = mapped.map_or("Sin asignar", |index| ACTION_LABELS[index]);
    let value_label = if event.kind == MidiMessageKind::Note {
        "Velocidad"
    } else {
        "Valor"
    };
    format!("{control} · {value_label} {} · {action}", event.value)
}

fn action_keys(bindings: &Bindings, index: usize) -> Vec<(MidiMessageKind, u8, u8)> {
    let mut keys: Vec<_> = bindings
        .iter()
        .filter_map(|(&key, binding)| (binding.action == index).then_some(key))
        .collect();
    keys.sort_by_key(|&key| binding_label(key));
    keys
}

fn send_bindings(bindings: &Bindings, updates: &UpdateSender) {
    let mut labels = vec![Vec::new(); ACTION_LABELS.len()];
    for (&key, binding) in bindings {
        if let Some(label) = labels.get_mut(binding.action) {
            label.push((binding_label(key), binding.reversed));
        }
    }
    let labels = labels
        .into_iter()
        .map(|mut entries| {
            entries.sort();
            let mut entries = entries.into_iter();
            [
                entries.next().unwrap_or_default(),
                entries.next().unwrap_or_default(),
            ]
        })
        .collect();
    let _ = updates.send(Update::MidiBindings(labels));
}

fn parse_map(data: &[u8]) -> Result<Bindings, String> {
    if data.len() > 64 * 1024 {
        return Err("El mapa supera 64 KiB.".into());
    }
    let json: serde_json::Value = serde_json::from_slice(data).map_err(|e| e.to_string())?;
    if json["format"] != "olooper-midi-map" || !matches!(json["version"].as_u64(), Some(1 | 2)) {
        return Err("Formato de mapa MIDI no compatible.".into());
    }
    let name = json["name"]
        .as_str()
        .ok_or("Nombre de mapa MIDI inválido.")?
        .trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(|c| c.is_control()) {
        return Err("Nombre de mapa MIDI inválido.".into());
    }
    let values = json["bindings"]
        .as_object()
        .ok_or("Asignaciones MIDI inválidas.")?;
    let mut bindings = Bindings::new();
    for (action, value) in values {
        let index = if action == "stop" {
            REMOVED_STOP
        } else {
            ACTION_IDS
                .iter()
                .position(|id| !id.is_empty() && id == action)
                .ok_or_else(|| format!("Acción MIDI no compatible: {action}"))?
        };
        let rows: Vec<&serde_json::Value> = if json["version"] == 2 {
            let rows = value
                .as_array()
                .filter(|rows| !rows.is_empty() && rows.len() <= 2)
                .ok_or("Asignaciones MIDI inválidas.")?;
            rows.iter().collect()
        } else {
            vec![value]
        };
        for value in rows {
            let kind = match value["kind"].as_str() {
                Some("note") => MidiMessageKind::Note,
                Some("cc") => MidiMessageKind::Cc,
                _ => return Err(format!("Tipo MIDI inválido: {action}")),
            };
            let channel = value["channel"]
                .as_u64()
                .filter(|n| (1..=16).contains(n))
                .ok_or("Canal MIDI inválido.")? as u8;
            let number = value["number"]
                .as_u64()
                .filter(|n| *n <= 127)
                .ok_or("Número MIDI inválido.")? as u8;
            let binding = Binding::parse(index, value, kind)?;
            if bindings.insert((kind, channel, number), binding).is_some() {
                return Err("Un control MIDI está asignado más de una vez.".into());
            }
        }
    }
    bindings.retain(|_, binding| binding.action != REMOVED_STOP);
    Ok(bindings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event() -> MidiMessage {
        MidiMessage {
            input_id: "input".into(),
            input_name: "Input".into(),
            kind: MidiMessageKind::Note,
            channel: 1,
            number: 42,
            value: 100,
        }
    }

    #[test]
    fn midi_input_wakes_worker_and_queued_commands_take_priority() {
        let (command_tx, command_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        command_tx.send(MidiCommand::Refresh).unwrap();
        event_tx.send(event()).unwrap();
        assert!(matches!(
            next_work(&command_rx, &event_rx, Duration::from_secs(3)),
            Work::Command(MidiCommand::Refresh)
        ));
        assert!(matches!(
            next_work(&command_rx, &event_rx, Duration::from_secs(3)),
            Work::Event(_)
        ));

        let (result_tx, result_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = next_work(&command_rx, &event_rx, Duration::from_secs(3));
            result_tx.send(matches!(result, Work::Event(_))).unwrap();
        });
        event_tx.send(event()).unwrap();
        assert!(result_rx.recv_timeout(Duration::from_secs(1)).unwrap());
        worker.join().unwrap();
    }

    #[test]
    fn output_preference_round_trips_and_rejects_invalid_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("midi-output.json");
        let (sender, receiver) = UpdateSender::channel(None);
        save_output_preference(Some(&path), Some("Controller#0"), &sender);
        assert!(receiver.try_recv().is_err());
        let value = crate::settings::read(&path).unwrap().unwrap();
        assert_eq!(
            parse_output_preference(&value).unwrap().as_deref(),
            Some("Controller#0")
        );
        save_output_preference(Some(&path), None, &sender);
        let value = crate::settings::read(&path).unwrap().unwrap();
        assert_eq!(parse_output_preference(&value).unwrap(), None);
        assert!(parse_output_preference(&serde_json::json!({"version": 1, "output": 17})).is_err());
        assert!(
            parse_output_preference(&serde_json::json!({"version": 2, "output": null})).is_err()
        );
    }

    #[test]
    fn portable_maps_round_trip_and_reject_invalid_bindings() {
        let mut original = Bindings::new();
        original.insert((MidiMessageKind::Note, 1, 42), Binding::new(0));
        original.insert((MidiMessageKind::Cc, 16, 127), Binding::new(11));
        let serialized = export_map(&original).unwrap();
        assert_eq!(parse_map(serialized.as_bytes()).unwrap(), original);
        let duplicate = br#"{"format":"olooper-midi-map","version":1,"name":"x","bindings":{"play-pause":{"kind":"note","channel":1,"number":5},"cue-1":{"kind":"note","channel":1,"number":5}}}"#;
        assert!(parse_map(duplicate).is_err());
        assert!(parse_map(&vec![0; 65537]).is_err());
        original.insert((MidiMessageKind::Note, 1, 12), Binding::new(2));
        assert!(export_map(&original).is_err());
        let saved = SavedBindings::from([("input".to_string(), original)]);
        assert_eq!(parse_saved(&saved_json(&saved)).unwrap(), saved);
        assert!(parse_saved(&serde_json::json!({"version": 1, "devices": {"x": [{"kind":"cc", "channel":0, "number":0, "action":0}]}})).is_err());
    }

    #[test]
    fn favorite_mapping_does_not_reinterpret_legacy_stop() {
        let legacy = serde_json::json!({"version": 1, "devices": {"x": [
            {"kind":"note", "channel":1, "number":5, "action":1},
            {"kind":"note", "channel":1, "number":6, "action":0}
        ]}});
        let parsed = parse_saved(&legacy).unwrap();
        assert_eq!(parsed["x"].len(), 1);
        assert!(!parsed["x"].contains_key(&(MidiMessageKind::Note, 1, 5)));
        let favorite = Bindings::from([((MidiMessageKind::Note, 1, 5), Binding::new(1))]);
        assert!(matches!(action(1), Some(Command::ToggleCurrentFavorite)));
        assert_eq!(
            parse_map(export_map(&favorite).unwrap().as_bytes()).unwrap(),
            favorite
        );
        let saved = SavedBindings::from([("x".into(), favorite)]);
        assert_eq!(parse_saved(&saved_json(&saved)).unwrap(), saved);
        let old_map = br#"{"format":"olooper-midi-map","version":1,"name":"x","bindings":{"stop":{"kind":"note","channel":1,"number":5},"play-pause":{"kind":"note","channel":1,"number":6}}}"#;
        assert_eq!(parse_map(old_map).unwrap(), parsed["x"]);
    }

    #[test]
    fn two_controls_per_action_round_trip_without_losing_either_deck() {
        let bindings = Bindings::from([
            ((MidiMessageKind::Note, 1, 42), Binding::new(0)),
            ((MidiMessageKind::Note, 2, 42), Binding::new(0)),
        ]);
        assert!(matches!(
            action(bindings[&(MidiMessageKind::Note, 1, 42)].action),
            Some(Command::TogglePlayback)
        ));
        assert!(matches!(
            action(bindings[&(MidiMessageKind::Note, 2, 42)].action),
            Some(Command::TogglePlayback)
        ));
        let json = export_map(&bindings).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&json).unwrap()["version"],
            2
        );
        assert_eq!(parse_map(json.as_bytes()).unwrap(), bindings);
        let saved = SavedBindings::from([("input".to_string(), bindings)]);
        assert_eq!(parse_saved(&saved_json(&saved)).unwrap(), saved);
        let too_many = serde_json::json!({"version": 1, "devices": {"x": [
            {"kind":"note", "channel":1, "number":1, "action":0},
            {"kind":"note", "channel":2, "number":1, "action":0},
            {"kind":"note", "channel":3, "number":1, "action":0}
        ]}});
        assert!(parse_saved(&too_many).is_err());
    }

    #[test]
    fn displayed_control_order_identifies_exactly_the_control_to_remove() {
        let first = (MidiMessageKind::Note, 1, 42);
        let second = (MidiMessageKind::Cc, 2, 9);
        let other = (MidiMessageKind::Note, 3, 10);
        let mut bindings = Bindings::from([
            (second, Binding::new(0)),
            (first, Binding::new(0)),
            (other, Binding::new(1)),
        ]);
        let ordered = action_keys(&bindings, 0);
        assert_eq!(ordered, vec![first, second]);
        let (sender, receiver) = UpdateSender::channel(None);
        send_bindings(&bindings, &sender);
        let Update::MidiBindings(labels) = receiver.recv().unwrap() else {
            panic!("expected labels")
        };
        assert_eq!(
            labels[0],
            [
                (binding_label(first), false),
                (binding_label(second), false)
            ]
        );
        bindings.remove(&ordered[1]);
        assert_eq!(action_keys(&bindings, 0), vec![first]);
        assert_eq!(bindings.get(&other), Some(&Binding::new(1)));
    }

    #[test]
    fn learn_slot_replaces_only_the_selected_control_and_rejects_conflicts() {
        let a = (MidiMessageKind::Note, 1, 10);
        let b = (MidiMessageKind::Note, 1, 20);
        let c = (MidiMessageKind::Note, 1, 30);
        let other = (MidiMessageKind::Cc, 1, 7);
        let mut bindings = Bindings::from([
            (a, Binding::new(0)),
            (b, Binding::new(0)),
            (other, Binding::new(1)),
        ]);
        let before = bindings.clone();
        assert!(assign_slot(&mut bindings, 0, 0, other).is_err());
        assert!(assign_slot(&mut bindings, 0, 0, b).is_err());
        assert_eq!(bindings, before);
        assert_eq!(assign_slot(&mut bindings, 0, 0, c).unwrap(), Some(a));
        assert_eq!(action_keys(&bindings, 0), vec![b, c]);
        assert_eq!(bindings.get(&other), Some(&Binding::new(1)));
        assert_eq!(assign_slot(&mut bindings, 0, 0, b).unwrap(), None);
        assert!(assign_slot(&mut Bindings::new(), 0, 1, a).is_err());
    }

    #[test]
    fn encoder_reverse_is_independent_and_survives_local_and_portable_maps() {
        let normal = (MidiMessageKind::Cc, 1, 10);
        let reverse = (MidiMessageKind::Cc, 2, 10);
        let legacy = serde_json::json!({"version": 2, "devices": {"x": [
            {"kind":"cc", "channel":1, "number":10, "action":LIBRARY_ENCODER}
        ]}});
        let mut saved = parse_saved(&legacy).unwrap();
        let bindings = saved.get_mut("x").unwrap();
        assert!(!bindings[&normal].reversed);
        bindings.insert(
            reverse,
            Binding {
                action: LIBRARY_ENCODER,
                reversed: true,
            },
        );
        for value in [1, 63, 65, 127] {
            assert_ne!(
                encoder_direction(value, bindings[&normal].reversed),
                encoder_direction(value, bindings[&reverse].reversed)
            );
        }
        for value in [0, 64] {
            assert_eq!(encoder_direction(value, true), None);
            assert_eq!(encoder_direction(value, false), None);
        }
        assert_eq!(encoder_direction(1, false), Some(1));
        assert_eq!(encoder_direction(127, true), Some(1));
        assert_eq!(
            parse_map(export_map(bindings).unwrap().as_bytes()).unwrap(),
            *bindings
        );
        assert_eq!(parse_saved(&saved_json(&saved)).unwrap(), saved);
    }
}

fn export_map(bindings: &Bindings) -> Result<String, String> {
    let mut values = serde_json::Map::new();
    let dual = bindings.values().any(|binding| {
        bindings
            .values()
            .filter(|other| other.action == binding.action)
            .count()
            > 1
    });
    for (&(kind, channel, number), binding) in bindings {
        let id = ACTION_IDS
            .get(binding.action)
            .filter(|id| !id.is_empty())
            .ok_or("La acción Bucle aún no se puede exportar al formato anterior.")?;
        let mut entry = serde_json::json!({
            "kind": if kind == MidiMessageKind::Note { "note" } else { "cc" },
            "channel": channel, "number": number
        });
        if binding.reversed {
            entry["reversed"] = true.into();
        }
        if dual {
            values
                .entry((*id).to_string())
                .or_insert_with(|| serde_json::json!([]))
                .as_array_mut()
                .expect("map entry is an array")
                .push(entry);
        } else {
            values.insert((*id).into(), entry);
        }
    }
    serde_json::to_string_pretty(&serde_json::json!({
        "format": "olooper-midi-map", "version": if dual { 2 } else { 1 }, "name": "Slint", "bindings": values
    }))
    .map_err(|e| e.to_string())
}

fn action(index: usize) -> Option<Command> {
    match index {
        0 => Some(Command::TogglePlayback),
        1 => Some(Command::ToggleCurrentFavorite),
        2 => Some(Command::ToggleLoop),
        3 => Some(Command::RandomNow),
        4 => Some(Command::Navigate(-1)),
        5 => Some(Command::Navigate(1)),
        6 => Some(Command::JumpCue(1)),
        7 => Some(Command::JumpCue(2)),
        8 => Some(Command::JumpCue(3)),
        9 => Some(Command::JumpCue(4)),
        10 => Some(Command::AdjustVolume(-5.0)),
        11 => Some(Command::AdjustVolume(5.0)),
        12 => Some(Command::ClearCue(2)),
        13 => Some(Command::ClearCue(3)),
        14 => Some(Command::ClearCue(4)),
        _ => None,
    }
}

fn encoder_direction(value: u8, reversed: bool) -> Option<i32> {
    let direction = match value {
        1..=63 => 1,
        65..=127 => -1,
        _ => return None,
    };
    Some(if reversed { -direction } else { direction })
}

fn set_light(manager: &mut MidiManager, key: (MidiMessageKind, u8, u8), enabled: bool) {
    if manager.connected_output().is_some() {
        let _ = manager.set_led(
            &MidiLedBinding {
                kind: key.0,
                channel: key.1,
                number: key.2,
            },
            enabled,
        );
    }
}

fn parse_output_preference(value: &serde_json::Value) -> Result<Option<String>, String> {
    if value["version"].as_u64() != Some(1) {
        return Err("Versión de salida MIDI no compatible".into());
    }
    match value.get("output") {
        Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(id))
            if !id.is_empty() && id.len() <= 4096 && !id.chars().any(char::is_control) =>
        {
            Ok(Some(id.clone()))
        }
        _ => Err("Salida MIDI guardada inválida".into()),
    }
}

fn save_output_preference(
    path: Option<&std::path::Path>,
    selected: Option<&str>,
    updates: &UpdateSender,
) {
    if let Some(path) = path {
        if let Err(error) =
            crate::settings::write(path, &serde_json::json!({"version": 1, "output": selected}))
        {
            let _ = updates.send(Update::MidiMessage(format!(
                "No se pudo guardar la salida MIDI: {error}"
            )));
        }
    }
}

fn refresh_outputs(
    manager: &mut MidiManager,
    bindings: &Bindings,
    selected: &Option<String>,
    retry: bool,
    updates: &UpdateSender,
) {
    match midi::list_outputs() {
        Ok(outputs) => {
            if manager
                .connected_output()
                .is_some_and(|connected| !outputs.iter().any(|output| output.id == connected.id))
            {
                manager.disconnect_output();
            }
            if retry && manager.connected_output().is_none() {
                if let Some(id) = selected
                    .as_ref()
                    .filter(|id| outputs.iter().any(|o| &o.id == *id))
                {
                    match manager.connect_output(id) {
                        Ok(_) => {
                            for key in bindings.keys().copied() {
                                set_light(manager, key, true);
                            }
                        }
                        Err(error) => {
                            let _ = updates.send(Update::MidiMessage(format!("MIDI: {error}")));
                        }
                    }
                }
            }
            let connected = manager.connected_output().is_some();
            let _ = updates.send(Update::MidiOutputs(outputs, selected.clone(), connected));
        }
        Err(error) => {
            let _ = updates.send(Update::MidiMessage(format!("MIDI: {error}")));
        }
    }
}

enum Work {
    Command(MidiCommand),
    Event(MidiMessage),
    Idle,
    Disconnected,
}

// Configuration commands take priority; otherwise sleep on MIDI input so that
// a controller event wakes the worker instead of waiting for the polling period.
fn next_work(
    commands: &mpsc::Receiver<MidiCommand>,
    events: &mpsc::Receiver<MidiMessage>,
    timeout: Duration,
) -> Work {
    match commands.try_recv() {
        Ok(command) => Work::Command(command),
        Err(mpsc::TryRecvError::Disconnected) => Work::Disconnected,
        Err(mpsc::TryRecvError::Empty) => match events.recv_timeout(timeout) {
            Ok(event) => Work::Event(event),
            Err(_) => Work::Idle,
        },
    }
}

pub fn worker(
    rx: mpsc::Receiver<MidiCommand>,
    commands: mpsc::Sender<Command>,
    updates: UpdateSender,
) {
    let mut manager = MidiManager::default();
    let (events, incoming) = mpsc::channel::<MidiMessage>();
    let input_activity = Arc::new(AtomicBool::new(false));
    let mut bindings = Bindings::new();
    let mut settings_path = crate::settings::directory().map(|p| p.join("midi.json"));
    let mut output_path = crate::settings::directory().map(|p| p.join("midi-output.json"));
    let mut selected_output = match output_path.as_deref().map(crate::settings::read) {
        Some(Ok(Some(value))) => match parse_output_preference(&value) {
            Ok(selected) => selected,
            Err(error) => {
                let _ = updates.send(Update::MidiMessage(format!(
                    "No se pudo leer la salida MIDI; no se sobrescribirá el archivo: {error}"
                )));
                output_path = None;
                None
            }
        },
        Some(Err(error)) => {
            let _ = updates.send(Update::MidiMessage(format!(
                "No se pudo leer la salida MIDI; no se sobrescribirá el archivo: {error}"
            )));
            output_path = None;
            None
        }
        _ => None,
    };
    let mut saved = match settings_path.as_deref().map(crate::settings::read) {
        Some(Ok(Some(value))) => match parse_saved(&value) {
            Ok(saved) => saved,
            Err(error) => {
                let _ = updates.send(Update::MidiMessage(format!(
                    "No se pudieron leer asignaciones MIDI; no se sobrescribirá el archivo: {error}"
                )));
                settings_path = None;
                SavedBindings::new()
            }
        },
        Some(Err(error)) => {
            let _ = updates.send(Update::MidiMessage(format!(
                "No se pudieron leer asignaciones MIDI; no se sobrescribirá el archivo: {error}"
            )));
            settings_path = None;
            SavedBindings::new()
        }
        _ => SavedBindings::new(),
    };
    let mut pressed_cc = HashSet::new();
    let mut learning = None;
    let mut connected_id = None;
    loop {
        let work = if manager.connected_input().is_some() {
            next_work(&rx, &incoming, Duration::from_millis(25))
        } else {
            rx.recv().map_or(Work::Disconnected, Work::Command)
        };
        let first_event = match work {
            Work::Event(event) => Some(event),
            work => {
                match work {
                    Work::Command(MidiCommand::Refresh) => {
                        match midi::list_inputs() {
                            Ok(inputs) => {
                                let _ = updates.send(Update::MidiInputs(inputs));
                            }
                            Err(error) => {
                                let _ = updates.send(Update::MidiMessage(format!("MIDI: {error}")));
                            }
                        }
                        refresh_outputs(&mut manager, &bindings, &selected_output, true, &updates);
                    }
                    Work::Command(MidiCommand::Connect(id)) => {
                        let events = events.clone();
                        let activity = input_activity.clone();
                        match manager.connect_with_activity(
                            &id,
                            move |message| {
                                let _ = events.send(message);
                            },
                            move || {
                                activity.store(true, Ordering::Relaxed);
                            },
                        ) {
                            Ok(info) => {
                                for key in bindings.keys().copied() {
                                    set_light(&mut manager, key, false);
                                }
                                bindings = saved.get(&info.id).cloned().unwrap_or_default();
                                for key in bindings.keys().copied() {
                                    set_light(&mut manager, key, true);
                                }
                                send_bindings(&bindings, &updates);
                                pressed_cc.clear();
                                learning = None;
                                connected_id = Some(info.id);
                                let _ = updates.send(Update::MidiLearning(None));
                                let _ = updates.send(Update::MidiConnected(info.name.clone()));
                                let _ = updates.send(Update::MidiMessage(format!(
                                    "Conectado: {}. Selecciona una acción y pulsa Aprender.",
                                    info.name
                                )));
                            }
                            Err(error) => {
                                for key in bindings.keys().copied() {
                                    set_light(&mut manager, key, false);
                                }
                                connected_id = None;
                                learning = None;
                                pressed_cc.clear();
                                let _ = updates.send(Update::MidiLearning(None));
                                let _ = updates.send(Update::MidiConnected(String::new()));
                                let _ = updates.send(Update::MidiMessage(format!("MIDI: {error}")));
                            }
                        }
                    }
                    Work::Command(MidiCommand::Disconnect) => {
                        for key in bindings.keys().copied() {
                            set_light(&mut manager, key, false);
                        }
                        manager.disconnect();
                        connected_id = None;
                        learning = None;
                        pressed_cc.clear();
                        let _ = updates.send(Update::MidiLearning(None));
                        let _ = updates.send(Update::MidiConnected(String::new()));
                        let _ = updates.send(Update::MidiMessage("MIDI desconectado.".into()));
                    }
                    Work::Command(MidiCommand::ConnectOutput(id)) => {
                        if let Some(id) = id {
                            match manager.connect_output(&id) {
                                Ok(info) => {
                                    for key in bindings.keys().copied() {
                                        set_light(&mut manager, key, true);
                                    }
                                    selected_output = Some(info.id.clone());
                                    let _ = updates.send(Update::MidiMessage(format!(
                                        "Salida MIDI conectada: {}.",
                                        info.name
                                    )));
                                    save_output_preference(
                                        output_path.as_deref(),
                                        selected_output.as_deref(),
                                        &updates,
                                    );
                                }
                                Err(error) => {
                                    let _ =
                                        updates.send(Update::MidiMessage(format!("MIDI: {error}")));
                                }
                            }
                        } else {
                            for key in bindings.keys().copied() {
                                set_light(&mut manager, key, false);
                            }
                            manager.disconnect_output();
                            selected_output = None;
                            let _ = updates
                                .send(Update::MidiMessage("Salida MIDI desconectada.".into()));
                            save_output_preference(output_path.as_deref(), None, &updates);
                        }
                        refresh_outputs(&mut manager, &bindings, &selected_output, false, &updates);
                    }
                    Work::Command(MidiCommand::Learn(index, slot)) => {
                        if manager.connected_input().is_some()
                            && index < ACTION_LABELS.len()
                            && slot < 2
                        {
                            if slot > action_keys(&bindings, index).len() {
                                let _ = updates.send(Update::MidiMessage(
                                    "Asigna primero el control 1.".into(),
                                ));
                                continue;
                            }
                            learning = Some((index, slot));
                            let _ = updates.send(Update::MidiLearning(learning));
                            let _ = updates.send(Update::MidiMessage(format!(
                        "{} · control {}: pulsa o mueve el control MIDI que quieras asignar.",
                        ACTION_LABELS[index],
                        slot + 1
                    )));
                        } else {
                            let _ = updates.send(Update::MidiMessage(
                                "Conecta una entrada MIDI primero.".into(),
                            ));
                        }
                    }
                    Work::Command(MidiCommand::CancelLearn) => {
                        if learning.take().is_some() {
                            let _ = updates.send(Update::MidiLearning(None));
                            let _ =
                                updates.send(Update::MidiMessage("Aprendizaje cancelado.".into()));
                        }
                    }
                    Work::Command(MidiCommand::Clear(index, slot)) => {
                        if let Some(key) = action_keys(&bindings, index).get(slot).copied() {
                            set_light(&mut manager, key, false);
                            bindings.remove(&key);
                        }
                        if learning.is_some_and(|(action, _)| action == index) {
                            learning = None;
                            let _ = updates.send(Update::MidiLearning(None));
                        }
                        send_bindings(&bindings, &updates);
                        save_bindings(
                            &manager,
                            &bindings,
                            &mut saved,
                            settings_path.as_deref(),
                            &updates,
                        );
                    }
                    Work::Command(MidiCommand::ToggleEncoderReverse(slot)) => {
                        if connected_id.is_none() {
                            continue;
                        }
                        let keys = action_keys(&bindings, LIBRARY_ENCODER);
                        let Some(key) = keys.get(slot).filter(|key| key.0 == MidiMessageKind::Cc)
                        else {
                            continue;
                        };
                        if let Some(binding) = bindings.get_mut(key) {
                            binding.reversed = !binding.reversed;
                            send_bindings(&bindings, &updates);
                            save_bindings(
                                &manager,
                                &bindings,
                                &mut saved,
                                settings_path.as_deref(),
                                &updates,
                            );
                        }
                    }
                    Work::Command(MidiCommand::Import(path)) => {
                        let result = (|| {
                            let mut data = Vec::new();
                            std::fs::File::open(path)
                                .map_err(|e| e.to_string())?
                                .take(64 * 1024 + 1)
                                .read_to_end(&mut data)
                                .map_err(|e| e.to_string())?;
                            parse_map(&data)
                        })();
                        match result {
                            Ok(imported) => {
                                learning = None;
                                let _ = updates.send(Update::MidiLearning(None));
                                for key in bindings.keys().copied() {
                                    set_light(&mut manager, key, false);
                                }
                                bindings = imported;
                                for key in bindings.keys().copied() {
                                    set_light(&mut manager, key, true);
                                }
                                send_bindings(&bindings, &updates);
                                save_bindings(
                                    &manager,
                                    &bindings,
                                    &mut saved,
                                    settings_path.as_deref(),
                                    &updates,
                                );
                                let _ = updates
                                    .send(Update::MidiMessage("Mapa MIDI importado.".into()));
                            }
                            Err(error) => {
                                let _ = updates.send(Update::MidiMessage(format!(
                                    "No se importó el mapa: {error}"
                                )));
                            }
                        }
                    }
                    Work::Command(MidiCommand::Export(path)) => {
                        let result = export_map(&bindings).and_then(|json| {
                            std::fs::OpenOptions::new()
                                .write(true)
                                .create_new(true)
                                .open(path)
                                .and_then(|mut file| file.write_all(json.as_bytes()))
                                .map_err(|e| e.to_string())
                        });
                        let message = match result {
                            Ok(()) => "Mapa MIDI exportado.".into(),
                            Err(error) => format!("No se exportó el mapa: {error}"),
                        };
                        let _ = updates.send(Update::MidiMessage(message));
                    }
                    Work::Disconnected => return,
                    Work::Idle => {}
                    Work::Event(_) => unreachable!(),
                }
                None
            }
        };
        if input_activity.swap(false, Ordering::Relaxed) {
            let _ = updates.send(Update::MidiInputActivity);
        }
        let mut last_received = None;
        for event in first_event.into_iter().chain(incoming.try_iter()).take(256) {
            if connected_id.as_deref() != Some(event.input_id.as_str()) {
                continue;
            }
            let event = last_received.insert(event);
            let key = (event.kind, event.channel, event.number);
            if event.value == 0 {
                pressed_cc.remove(&key);
                continue;
            }
            if learning.is_some_and(|(index, _)| index == LIBRARY_ENCODER)
                && event.kind != MidiMessageKind::Cc
            {
                let _ = updates.send(Update::MidiMessage(
                    "El encoder de biblioteca necesita un control CC relativo.".into(),
                ));
                continue;
            }
            let encoder = learning
                .map(|(index, _)| index)
                .or_else(|| bindings.get(&key).map(|binding| binding.action))
                == Some(LIBRARY_ENCODER);
            if event.kind == MidiMessageKind::Cc && !encoder && !pressed_cc.insert(key) {
                continue;
            }
            if let Some((index, slot)) = learning.take() {
                let _ = updates.send(Update::MidiLearning(None));
                let old = match assign_slot(&mut bindings, index, slot, key) {
                    Ok(old) => old,
                    Err(error) => {
                        let _ = updates.send(Update::MidiMessage(error));
                        continue;
                    }
                };
                if let Some(old) = old {
                    set_light(&mut manager, old, false);
                }
                set_light(&mut manager, key, true);
                send_bindings(&bindings, &updates);
                save_bindings(
                    &manager,
                    &bindings,
                    &mut saved,
                    settings_path.as_deref(),
                    &updates,
                );
                let _ = updates.send(Update::MidiMessage(format!(
                    "{} asignado: canal {}, control {}.",
                    ACTION_LABELS[index], event.channel, event.number
                )));
            } else if let Some(&Binding {
                action: index,
                reversed,
            }) = bindings.get(&key)
            {
                let _ = updates.send(Update::MidiActivity(index));
                let navigation = match index {
                    LIBRARY_ENCODER if event.kind == MidiMessageKind::Cc => {
                        encoder_direction(event.value, reversed)
                    }
                    16 => Some(-1),
                    17 => Some(1),
                    18 => Some(2),
                    19 => Some(-2),
                    _ => None,
                };
                if let Some(direction) = navigation {
                    let _ = updates.send(Update::MidiNavigation(direction));
                } else if let Some(command) = action(index) {
                    let _ = commands.send(command);
                }
            }
        }
        if let Some(event) = last_received {
            let key = (event.kind, event.channel, event.number);
            let _ = updates.send(Update::MidiReceived(received_label(
                &event,
                bindings.get(&key).map(|binding| binding.action),
            )));
        }
    }
}
#[test]
fn incoming_monitor_labels_unassigned_controls_and_raw_values() {
    let event = MidiMessage {
        input_id: "test".into(),
        input_name: "Test".into(),
        kind: MidiMessageKind::Cc,
        channel: 2,
        number: 42,
        value: 0,
    };
    assert_eq!(
        received_label(&event, None),
        "Canal 2 · CC 42 · Valor 0 · Sin asignar"
    );
    assert_eq!(
        received_label(&event, Some(0)),
        "Canal 2 · CC 42 · Valor 0 · Reproducir / pausar"
    );
}
