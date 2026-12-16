use gpui_kit::{Hsla, rgb};

/// Ink shades plus a single accent. Vermilion is reserved for what needs attention.
#[derive(Clone, Copy)]
pub struct Palette {
    pub background: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub selection: Hsla,
    pub line: Hsla,
    pub ring: Hsla,
    pub vermilion: Hsla,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        let [background, text, muted, selection, line, ring, vermilion] = if dark {
            [
                0x1b1a19, 0xebe8e3, 0xa19b94, 0x2c2a28, 0x383532, 0x79736d, 0xee6b50,
            ]
        } else {
            [
                0xfbfaf8, 0x23211f, 0x69645f, 0xedeae5, 0xdedad4, 0x9a948d, 0xc43e26,
            ]
        }
        .map(|hex| Hsla::from(rgb(hex)));
        Self {
            background,
            text,
            muted,
            selection,
            line,
            ring,
            vermilion,
        }
    }
}
