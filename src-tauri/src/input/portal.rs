//! Input for a Wayland desktop, which takes it only for the session its person agreed to.

use super::linux::{Action, Desktop};
use super::protocol::Button;
use crate::error::AppResult;
use crate::linux::portal;

pub struct Portal;

impl Desktop for Portal {
    fn post(&mut self, actions: &[Action]) -> AppResult<()> {
        // Nothing is shared yet, or no longer: then there is nothing to control either.
        let Some(desktop) = portal::current().filter(|d| !d.is_closed()) else { return Ok(()) };
        tauri::async_runtime::block_on(async {
            for action in actions {
                let done = match *action {
                    Action::MoveTo { x, y } => desktop.move_to(x, y).await,
                    Action::Button { button, down } => desktop.press(button_code(button), down, false).await,
                    Action::Notches { horizontal, count } => desktop.scroll(horizontal, count).await,
                    Action::Key { code, down } => desktop.press(code, down, true).await,
                };
                if let Err(e) = done {
                    tracing::debug!("input was not taken: {e}");
                }
            }
        });
        Ok(())
    }
}

/// `linux/input-event-codes.h`.
fn button_code(button: Button) -> u16 {
    match button {
        Button::Left => 0x110,
        Button::Right => 0x111,
        Button::Middle => 0x112,
        Button::Back => 0x113,
        Button::Forward => 0x114,
    }
}
