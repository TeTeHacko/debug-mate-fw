//! CMSIS-DAP protocol constants (`DAP.h`).

/// `DAP_Info` command.
pub const ID_DAP_INFO: u8 = 0x00;
/// `DAP_HostStatus` command.
pub const ID_DAP_HOST_STATUS: u8 = 0x01;
/// `DAP_Connect` command.
pub const ID_DAP_CONNECT: u8 = 0x02;
/// `DAP_Disconnect` command.
pub const ID_DAP_DISCONNECT: u8 = 0x03;
/// `DAP_TransferConfigure` command.
pub const ID_DAP_TRANSFER_CONFIGURE: u8 = 0x04;
/// `DAP_Transfer` command.
pub const ID_DAP_TRANSFER: u8 = 0x05;
/// `DAP_TransferBlock` command.
pub const ID_DAP_TRANSFER_BLOCK: u8 = 0x06;
/// `DAP_TransferAbort` command (handled by the transport through [`AbortFlag`](crate::AbortFlag)).
pub const ID_DAP_TRANSFER_ABORT: u8 = 0x07;
/// `DAP_WriteABORT` command.
pub const ID_DAP_WRITE_ABORT: u8 = 0x08;
/// `DAP_Delay` command.
pub const ID_DAP_DELAY: u8 = 0x09;
/// `DAP_ResetTarget` command.
pub const ID_DAP_RESET_TARGET: u8 = 0x0A;
/// `DAP_SWJ_Pins` command.
pub const ID_DAP_SWJ_PINS: u8 = 0x10;
/// `DAP_SWJ_Clock` command.
pub const ID_DAP_SWJ_CLOCK: u8 = 0x11;
/// `DAP_SWJ_Sequence` command.
pub const ID_DAP_SWJ_SEQUENCE: u8 = 0x12;
/// `DAP_SWD_Configure` command.
pub const ID_DAP_SWD_CONFIGURE: u8 = 0x13;
/// `DAP_JTAG_Sequence` command (answered with an error: no JTAG).
pub const ID_DAP_JTAG_SEQUENCE: u8 = 0x14;
/// `DAP_JTAG_Configure` command (answered with an error: no JTAG).
pub const ID_DAP_JTAG_CONFIGURE: u8 = 0x15;
/// `DAP_JTAG_IDCODE` command (answered with an error: no JTAG).
pub const ID_DAP_JTAG_IDCODE: u8 = 0x16;
/// `DAP_SWD_Sequence` command.
pub const ID_DAP_SWD_SEQUENCE: u8 = 0x1D;
/// `DAP_QueueCommands` command.
pub const ID_DAP_QUEUE_COMMANDS: u8 = 0x7E;
/// `DAP_ExecuteCommands` command.
pub const ID_DAP_EXECUTE_COMMANDS: u8 = 0x7F;
/// First vendor command.
pub const ID_DAP_VENDOR0: u8 = 0x80;
/// Last vendor command.
pub const ID_DAP_VENDOR31: u8 = 0x9F;
/// Response id of an unknown command.
pub const ID_DAP_INVALID: u8 = 0xFF;

/// Success status.
pub const DAP_OK: u8 = 0;
/// Failure status.
pub const DAP_ERROR: u8 = 0xFF;

/// `DAP_Info`: vendor name.
pub const INFO_VENDOR: u8 = 1;
/// `DAP_Info`: product name.
pub const INFO_PRODUCT: u8 = 2;
/// `DAP_Info`: serial number.
pub const INFO_SER_NUM: u8 = 3;
/// `DAP_Info`: CMSIS-DAP protocol version.
pub const INFO_DAP_FW_VER: u8 = 4;
/// `DAP_Info`: target device vendor.
pub const INFO_DEVICE_VENDOR: u8 = 5;
/// `DAP_Info`: target device name.
pub const INFO_DEVICE_NAME: u8 = 6;
/// `DAP_Info`: target board vendor.
pub const INFO_BOARD_VENDOR: u8 = 7;
/// `DAP_Info`: target board name.
pub const INFO_BOARD_NAME: u8 = 8;
/// `DAP_Info`: product firmware version.
pub const INFO_PRODUCT_FW_VER: u8 = 9;
/// `DAP_Info`: capabilities (two bytes).
pub const INFO_CAPABILITIES: u8 = 0xF0;
/// `DAP_Info`: timestamp clock in Hz.
pub const INFO_TIMESTAMP_CLOCK: u8 = 0xF1;
/// `DAP_Info`: UART RX buffer size.
pub const INFO_UART_RX_BUFFER_SIZE: u8 = 0xFB;
/// `DAP_Info`: UART TX buffer size.
pub const INFO_UART_TX_BUFFER_SIZE: u8 = 0xFC;
/// `DAP_Info`: SWO buffer size.
pub const INFO_SWO_BUFFER_SIZE: u8 = 0xFD;
/// `DAP_Info`: packet count.
pub const INFO_PACKET_COUNT: u8 = 0xFE;
/// `DAP_Info`: packet size.
pub const INFO_PACKET_SIZE: u8 = 0xFF;

/// `DAP_Connect` port: autodetect (= the default port, SWD).
pub const PORT_AUTODETECT: u8 = 0;
/// Port disabled.
pub const PORT_DISABLED: u8 = 0;
/// SWD port.
pub const PORT_SWD: u8 = 1;
/// JTAG port (not supported).
pub const PORT_JTAG: u8 = 2;

/// `DAP_SWJ_Pins` bit: SWCLK.
pub const SWJ_SWCLK_TCK: u32 = 0;
/// `DAP_SWJ_Pins` bit: SWDIO.
pub const SWJ_SWDIO_TMS: u32 = 1;
/// `DAP_SWJ_Pins` bit: TDI (no such pin on the Mate).
pub const SWJ_TDI: u32 = 2;
/// `DAP_SWJ_Pins` bit: TDO (no such pin on the Mate).
pub const SWJ_TDO: u32 = 3;
/// `DAP_SWJ_Pins` bit: nTRST (no such pin on the Mate).
pub const SWJ_NTRST: u32 = 5;
/// `DAP_SWJ_Pins` bit: nRESET.
pub const SWJ_NRESET: u32 = 7;

/// Transfer request bit: access port (else debug port).
pub const TRANSFER_APNDP: u32 = 1 << 0;
/// Transfer request bit: read (else write).
pub const TRANSFER_RNW: u32 = 1 << 1;
/// Transfer request bit: register address bit 2.
pub const TRANSFER_A2: u32 = 1 << 2;
/// Transfer request bit: register address bit 3.
pub const TRANSFER_A3: u32 = 1 << 3;
/// Transfer request bit: read with value match.
pub const TRANSFER_MATCH_VALUE: u32 = 1 << 4;
/// Transfer request bit: write the match mask.
pub const TRANSFER_MATCH_MASK: u32 = 1 << 5;
/// Transfer request bit: capture a timestamp.
pub const TRANSFER_TIMESTAMP: u32 = 1 << 7;

/// ACK: OK.
pub const ACK_OK: u32 = 1 << 0;
/// ACK: WAIT.
pub const ACK_WAIT: u32 = 1 << 1;
/// ACK: FAULT.
pub const ACK_FAULT: u32 = 1 << 2;
/// Transfer status: protocol / parity error.
pub const ACK_ERROR: u32 = 1 << 3;
/// Transfer status flag: the value match failed.
pub const ACK_MISMATCH: u32 = 1 << 4;

/// DP register: ABORT (write) at address 0.
pub const DP_ABORT: u32 = 0x00;
/// DP register: CTRL/STAT.
pub const DP_CTRL_STAT: u32 = 0x04;
/// DP register: SELECT.
pub const DP_SELECT: u32 = 0x08;
/// DP register: RDBUFF (read).
pub const DP_RDBUFF: u32 = 0x0C;

/// `DAP_SWD_Sequence` info: clock count mask (0 = 64).
pub const SEQ_CLK: u32 = 0x3F;
/// `DAP_SWD_Sequence` info: capture SWDIO (else drive it).
pub const SEQ_DIN: u32 = 0x80;
