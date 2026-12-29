//! Native keyboard and pointer mapping for single-line [`TextField`]s.
//!
//! The editing model lives in the GUI-free `view` crate. This module is the
//! Windows-specific bridge: it maps virtual keys to editing operations and
//! connects the shared clipboard without teaching `view` about Win32.

use crate::platform;
use view::TextField;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// Character index for a UTF-16 hit-test position. A point in the trailing
/// half of a glyph belongs after that character, which is what DirectWrite's
/// `trailing` flag reports.
pub(crate) fn char_at(value: &str, units: u32, trailing: bool) -> usize {
    let mut index = 0;
    let mut at = 0u32;
    for ch in value.chars() {
        if at >= units {
            break;
        }
        at += ch.len_utf16() as u32;
        index += 1;
    }
    if trailing {
        index = (index + 1).min(value.chars().count());
    }
    index
}

/// Apply a navigation, deletion, undo or clipboard key to a single-line field.
/// Returns whether the field's text changed, so callers can refresh anything
/// derived from it (search matches, the file filter, ...).
pub(crate) fn field_key(field: &mut TextField, vk: u16, ctrl: bool, shift: bool) -> bool {
    if ctrl {
        match vk {
            v if v == VK_Z.0 => {
                return if shift { field.redo() } else { field.undo() };
            }
            v if v == VK_Y.0 && !shift => {
                return field.redo();
            }
            v if v == VK_A.0 && !shift => {
                field.select_all();
                return false;
            }
            v if v == VK_C.0 && !shift => {
                let text = field.copy();
                if !text.is_empty() {
                    platform::clipboard_set(&text);
                }
                return false;
            }
            v if v == VK_X.0 && !shift => {
                let text = field.cut();
                if !text.is_empty() {
                    platform::clipboard_set(&text);
                    return true;
                }
                return false;
            }
            v if v == VK_V.0 && !shift => {
                let text = platform::clipboard_get();
                return !text.is_empty() && field.insert(&text);
            }
            v if v == VK_BACK.0 => return field.delete_word_backward(),
            v if v == VK_DELETE.0 => return field.delete_word_forward(),
            v if v == VK_LEFT.0 => {
                field.move_word_left(shift);
                return false;
            }
            v if v == VK_RIGHT.0 => {
                field.move_word_right(shift);
                return false;
            }
            v if v == VK_HOME.0 => {
                field.move_home(shift);
                return false;
            }
            v if v == VK_END.0 => {
                field.move_end(shift);
                return false;
            }
            _ => return false,
        }
    }
    match vk {
        v if v == VK_BACK.0 => field.delete_backward(),
        v if v == VK_DELETE.0 => field.delete_forward(),
        v if v == VK_LEFT.0 => {
            field.move_left(shift);
            false
        }
        v if v == VK_RIGHT.0 => {
            field.move_right(shift);
            false
        }
        v if v == VK_HOME.0 => {
            field.move_home(shift);
            false
        }
        v if v == VK_END.0 => {
            field.move_end(shift);
            false
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trailing_hit_lands_after_the_character() {
        assert_eq!(char_at("notes.md", 0, false), 0);
        // The right half of the first glyph means the caret sits after it.
        assert_eq!(char_at("notes.md", 0, true), 1);
        assert_eq!(char_at("notes.md", 3, false), 3);
        assert_eq!(char_at("notes.md", 3, true), 4);
        // Clicking past the end stays at the end.
        assert_eq!(char_at("notes.md", 8, true), 8);

        // A surrogate pair is two UTF-16 units but one character.
        assert_eq!(char_at("a😀b", 1, true), 2);
        assert_eq!(char_at("a😀b", 3, false), 2);
    }

    #[test]
    fn navigation_and_editing_keys_route_through_the_field_model() {
        let mut field = TextField::new("alpha beta");
        field_key(&mut field, VK_HOME.0, false, false);
        assert_eq!(field.caret(), 0);
        field_key(&mut field, VK_RIGHT.0, true, true);
        assert_eq!(field.caret(), 5);
        field_key(&mut field, VK_BACK.0, false, false);
        assert_eq!(field.text(), " beta");
        field_key(&mut field, VK_Z.0, true, false);
        assert_eq!(field.text(), "alpha beta");
        field_key(&mut field, VK_A.0, true, false);
        assert_eq!(field.selection(), 0..10);
    }
}
