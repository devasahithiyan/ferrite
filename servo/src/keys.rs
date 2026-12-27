//! Translates the window library's keyboard events into Servo's.

use std::str::FromStr;

use servo::{Code, Key, KeyState, KeyboardEvent, Modifiers, NamedKey};
use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{Key as WinitKey, ModifiersState, NamedKey as WinitNamed, PhysicalKey};

pub fn modifiers(state: ModifiersState) -> Modifiers {
    let mut out = Modifiers::empty();
    out.set(Modifiers::SHIFT, state.shift_key());
    out.set(Modifiers::CONTROL, state.control_key());
    out.set(Modifiers::ALT, state.alt_key());
    out.set(Modifiers::META, state.super_key());
    out
}

pub fn event(event: &KeyEvent, modifiers: Modifiers) -> KeyboardEvent {
    let state = match event.state {
        ElementState::Pressed => KeyState::Down,
        ElementState::Released => KeyState::Up,
    };
    // Both libraries use the names from the web's keyboard specification.
    let key = match &event.logical_key {
        WinitKey::Character(text) => Key::Character(text.to_string()),
        WinitKey::Named(WinitNamed::Space) => Key::Character(" ".into()),
        WinitKey::Named(WinitNamed::Super) => Key::Named(NamedKey::Meta),
        WinitKey::Named(name) => {
            Key::Named(NamedKey::from_str(&format!("{name:?}")).unwrap_or(NamedKey::Unidentified))
        }
        _ => Key::Named(NamedKey::Unidentified),
    };
    let code = match event.physical_key {
        PhysicalKey::Code(code) => match format!("{code:?}").as_str() {
            "SuperLeft" => Code::MetaLeft,
            "SuperRight" => Code::MetaRight,
            name => Code::from_str(name).unwrap_or(Code::Unidentified),
        },
        PhysicalKey::Unidentified(_) => Code::Unidentified,
    };
    KeyboardEvent::new_without_event(state, key, code, Default::default(), modifiers, event.repeat, false)
}
