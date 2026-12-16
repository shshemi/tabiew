use ratatui::style::Color;

use crate::new_tui::themes::styler::SixColorsTwoRowsStyler;

#[derive(Debug, Default, Clone, Eq, PartialEq)]
pub struct Darkermatrix;

impl SixColorsTwoRowsStyler for Darkermatrix {
    const BACKGROUND: Color = Color::from_u32(0x00070c0e);
    const LIGHT_BACKGROUND: Color = Color::from_u32(0x00272C2E);
    const FOREGROUND: Color = Color::from_u32(0x004a6828);
    const DARK_FOREGROUND: Color = Color::from_u32(0x003a5818);

    const COLORS: [Color; 6] = [
        Color::from_u32(0x0000381d),
        Color::from_u32(0x0090d762),
        Color::from_u32(0x00e2e500),
        Color::from_u32(0x0000ff87),
        Color::from_u32(0x00412a4d),
        Color::from_u32(0x00176c73),
    ];
    const DARK_COLORS: [Color; 6] = [
        Color::from_u32(0x0000381d),
        Color::from_u32(0x0090d762),
        Color::from_u32(0x00e2e500),
        Color::from_u32(0x0000ff87),
        Color::from_u32(0x00412a4d),
        Color::from_u32(0x00176c73),
    ];

    const ROW_BACKGROUNDS: [Color; 2] = [Color::from_u32(0x000D1214), Color::from_u32(0x0013181A)];
    const HIGHLIGHT_BACKGROUND: Color = Color::from_u32(0x002a4520);
    const HIGHLIGHT_FOREGROUND: Color = Self::BACKGROUND;

    const STATUS_BAR_ERROR: Color = Color::from_u32(0x003F761C);
}
