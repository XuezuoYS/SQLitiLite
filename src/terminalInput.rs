use crossterm::event::{KeyCode as K, KeyEvent, KeyEventKind, KeyModifiers as M};
use std::collections::VecDeque;

// Translate only on the workspace, never in an input field or confirmation.
pub fn workspaceKey(mut key: KeyEvent) -> KeyEvent {
    if key.modifiers.intersects(M::CONTROL | M::ALT) {
        return key;
    }
    key.code = match key.code {
        K::Char('?') => K::F(1),
        K::Char('0') => K::F(10),
        K::Char(c @ '1'..='9') => K::F(c as u8 - b'0'),
        K::Char('h') => K::Left,
        K::Char('j') => K::Down,
        K::Char('k') => K::Up,
        K::Char('l') => K::Right,
        K::Char('n') => K::PageDown,
        K::Char('p') => K::PageUp,
        other => other,
    };
    key
}

pub fn navigation(k: KeyEvent) -> bool {
    k.kind != KeyEventKind::Release
        && !k.modifiers.intersects(M::ALT | M::CONTROL)
        && matches!(
            k.code,
            K::PageDown | K::PageUp | K::Up | K::Down | K::Left | K::Right
        )
}

#[derive(Default)]
pub struct Pending {
    keys: VecDeque<KeyEvent>,
}
impl Pending {
    pub fn push(&mut self, k: KeyEvent) {
        let k = workspaceKey(k);
        if navigation(k) && self.keys.len() < 32 {
            self.keys.push_back(k);
        }
    }
    pub fn next(&mut self) -> Option<KeyEvent> {
        self.keys.pop_front()
    }
    pub fn clear(&mut self) {
        self.keys.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bufferOnlyNavigation() {
        let mut pending = Pending::default();
        for code in [
            K::Enter,
            K::Char('s'),
            K::Delete,
            K::Char('n'),
            K::Char('j'),
            K::Char('q'),
            K::F(7),
        ] {
            pending.push(KeyEvent::new(code, M::NONE));
        }
        pending.push(KeyEvent::new(K::Char('n'), M::CONTROL));
        pending.push(KeyEvent::new_with_kind(
            K::Down,
            M::NONE,
            KeyEventKind::Release,
        ));
        assert_eq!(pending.next().unwrap().code, K::PageDown);
        assert_eq!(pending.next().unwrap().code, K::Down);
        assert!(pending.next().is_none());
        for _ in 0..100 {
            pending.push(KeyEvent::new(K::Right, M::NONE));
        }
        assert_eq!(pending.keys.len(), 32);
        pending.clear();
        assert!(pending.next().is_none());
    }
}
