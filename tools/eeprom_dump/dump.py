#!/usr/bin/env python3
"""READ-ONLY dump of I²C EEPROM 0x50 (1 KB) from the XIAO Debug Mate — without writing to flash.

The Mate must be in the ROM bootloader (hold BOOT while connecting USB). The script loads a
RAM-only application (esptool load-ram), reads its output in the same process
(reopening the port would reset USB-Serial-JTAG), verifies that two consecutive
dumps are identical, and stores the binary + the decoded 57 doubles (stock EEPROM_VALUE_T).

    FW_DIR=$PWD . tools/idf-env.sh      # the pinned ESP-IDF
    (cd tools/eeprom_dump && idf.py set-target esp32s3 build)
    python3 tools/eeprom_dump/dump.py /dev/serial/by-id/<…> backup/eeprom-0x50-<mac>.bin

Note: after the dump the chip stays in download mode — unplug and reconnect without BOOT.
"""

import re
import struct
import sys
import time
from pathlib import Path

from esptool.cmds import detect_chip, load_ram

APP = Path(__file__).resolve().parent / "build" / "eeprom_dump.bin"


def parse_dumps(text: str) -> list[bytes]:
    out = []
    for block in re.findall(
        r"EEPROM_DUMP_BEGIN\r?\n(.*?)EEPROM_DUMP_END", text, re.DOTALL
    ):
        data = bytearray()
        for line in block.strip().splitlines():
            m = re.fullmatch(r"([0-9A-F]{4}):((?: [0-9A-F]{2}){16})", line.strip())
            if not m or int(m.group(1), 16) != len(data):
                raise ValueError(f"invalid dump line: {line!r}")
            data += bytes(int(x, 16) for x in m.group(2).split())
        if len(data) != 1024:
            raise ValueError(f"dump has {len(data)} B instead of 1024")
        out.append(bytes(data))
    return out


def main() -> int:
    if len(sys.argv) != 3 or not sys.argv[1].startswith("/dev/serial/by-id/"):
        print(__doc__)
        print(
            "ERROR: use a port from /dev/serial/by-id/ and an output file",
            file=sys.stderr,
        )
        return 2
    port_path, out_path = sys.argv[1], Path(sys.argv[2])

    esp = detect_chip(port_path, connect_mode="no-reset")
    load_ram(esp, str(APP))
    port = esp._port  # same port, no reopening (= reset)
    port.timeout = 0.5

    buf = b""
    deadline = time.time() + 20
    while time.time() < deadline and buf.count(b"EEPROM_DUMP_END") < 2:
        buf += port.read(4096)
        if b"EEPROM_DUMP_FAILED" in buf or b"EEPROM_ERROR" in buf:
            break
    text = buf.decode(errors="replace")
    for line in text.splitlines():
        if "EEPROM_ERROR" in line or "EEPROM_DUMP_FAILED" in line:
            print(line, file=sys.stderr)

    dumps = parse_dumps(text)
    if len(dumps) < 2 or any(d != dumps[0] for d in dumps):
        print(f"ERROR: need 2 identical dumps, have {len(dumps)}", file=sys.stderr)
        return 1

    data = dumps[0]
    out_path.write_bytes(data)
    values = struct.unpack("<57d", data[:456])
    with out_path.with_suffix(out_path.suffix + ".txt").open("w") as f:
        for i, v in enumerate(values):
            f.write(f"[{i:2d}] {v!r}\n")
    print(
        f"OK: {out_path} (1024 B), {sum(v != 0 for v in values)}/57 non-zero coefficients"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
