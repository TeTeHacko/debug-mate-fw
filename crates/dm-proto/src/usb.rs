//! How the Mate shows up on USB: identifiers and endpoints the host side needs (the host tools and
//! the Android app find the device and its interfaces by these).

/// Espressif's vendor id.
pub const VID: u16 = 0x303A;
/// The product id allocated to this firmware.
pub const PID: u16 = 0x8440;
/// Product id of older builds (`TinyUSB`'s default); found together with the "Debug Mate" product name.
pub const PID_LEGACY: u16 = 0x4001;
/// Both product ids a Mate may have.
pub const PIDS: [u16; 2] = [PID, PID_LEGACY];

/// `bmRequestType` of a vendor request to the device, host → device.
pub const REQ_OUT: u8 = 0x40;
/// `bmRequestType` of a vendor request to the device, device → host.
pub const REQ_IN: u8 = 0xC0;

/// The sample stream: the vendor interface's bulk IN endpoint.
pub const EP_STREAM_IN: u8 = 0x84;
/// The CDC data IN endpoint (the UART bridge, the display protocol from the target).
pub const EP_CDC_IN: u8 = 0x82;
/// The CDC data OUT endpoint (bytes to the target, the display protocol's key presses).
pub const EP_CDC_OUT: u8 = 0x01;
/// Class of the CDC communication interface.
pub const CLASS_CDC_COMM: u8 = 0x02;
/// Class of the CDC data interface.
pub const CLASS_CDC_DATA: u8 = 0x0A;
/// Full speed: the largest bulk packet.
pub const MAX_PACKET: usize = 64;

/// `SET_CONTROL_LINE_STATE` (CDC class request): wValue bit 0 = DTR. The Mate sends CDC data only
/// while DTR is set.
pub const CDC_SET_CONTROL_LINE_STATE: u8 = 0x22;
/// `bmRequestType` of a class request to an interface, host → device.
pub const CDC_REQ_TYPE: u8 = 0x21;

/// The text a display sender waits for before it starts (`docs/DISPLAY.md`): a host that opens the
/// port writes it, with NULs around, so the sender can see it as a delimited run.
pub const DISPLAY_JOIN: &[u8; 9] = b"\0hello\r\n\0";
