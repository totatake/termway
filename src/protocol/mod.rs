pub mod jpeg;
pub mod jpeg_simd;
pub mod keyboard;
pub mod kitty;
pub mod sgr_mouse;

pub use jpeg::{JpegEncoder, JpegSubsampling, TINY_1X1_JPEG_BASE64};
pub use jpeg_simd::JpegBackend;
pub use kitty::{KittyEncoder, KittyStreamEncoder, KittyTransferMode};
pub mod sixel;
pub use keyboard::{KeyCode, KeyEvent, KeyboardParser};
pub use sgr_mouse::{MouseAction, MouseButton, MouseEvent, SgrMouseParser};
pub use sixel::{SixelEncoder, SixelPaletteMode, SixelStreamEncoder};
