# XIAO Debug Mate — hardware verified from the schematic

Source: `Seeed_Studio_XIAO_Debug_Mate_V1.0_SCH_20250926.pdf` (upstream `Seeed-Studio/OSHW-XIAO-Debug-Mate`, commit `51769f4`, KiCad 9.0, 7 A3 pages).
Unless stated otherwise, "p. N" = PDF page. Note: the index on page 1 gives the old sheet name "RP2350&Type C Power IN", but the sheet contains the ESP32-S3 (stale name, RP2350 does not appear in the schematic).

Page contents: 1 = index, 2 = changelog (v1.0 only), 3 = block diagram, 4 = power topology, 5 = ESP32-S3 + USB-C + DC-DC + buttons + encoder + flash, 6 = EEPROM, XIAO interface, Grove, UART mux, LCD, 7 = LEDs, LM27762, analog part + INA228.

"Verified" column: yes / partially / no. "Unverified" = cannot be determined unambiguously from the schematic.

## 1. Display (p. 6, section "SPI LCD", connector J3)

| Item | Value | Verified | Source |
|---|---|---|---|
| SPI signals | CS=IO10, MOSI=IO11, SCK=IO12, D/C=IO14, RST=IO21; MISO not connected | yes | p. 6 J3 (via 0R R115, R122, R116, R85, R151); p. 5 U4 pins |
| Backlight | IO38 → R18 1K → gate of Q5 (CJ1012, N-MOS), R94 10K pull-down; Q5 switches the cathode `LEDK` to GND, R39 10R in series. Active HIGH, PWM possible | yes | p. 6 Q5, R18, R94, R39 |
| LCD supply | `+3.3V_LCD` = +3V3 via ferrite FB3 (120R) | yes | p. 6 FB3 |
| CS pull-up | R37 4.7K from `+3.3V_LCD` to CS | yes | p. 6 R37 |
| TE | The net label `SOC_IO13_LCD/TE` exists only at the MCU (p. 5), there is no TE pin on J3 → IO13 is actually unconnected | yes | p. 5 pin 18, p. 6 J3 |
| LCD reset | IO21 → LCD RST; additionally Schottky D14 (B0540WS-7) between `RUN` and `LCD/RST` – the Reset button (RUN) also pulls LCD RST low | yes (diode direction read from the drawing) | p. 6 D14 |
| J3 pinout (14-pin FPC) | 1 GND, 2 LEDK, 3+4 +3.3V_LCD, 5+6 GND, 7 D/C, 8 CS, 9 SCK, 10 MOSI, 11 RST, 12–14 GND | yes | p. 6 J3 |
| ESD | ESDPSA0402V05 (D20–D25) on D/C, CS, SCK, MOSI, RST, +3.3V_LCD | yes | p. 6 |
| Controller | ST7789 **not stated in the schematic**; the block diagram only says "2.01 inch LCD". Stock FW assumes ST7789 | no | p. 3; stock `Setup240_ST7789.h` |
| Resolution | **Unverified.** The schematic does not state it. Stock FW (`Global.h`, `Setup240_ST7789.h`, `4_Hardware/README.md`) uses 240×320; there is no FPC/panel marking in the schematic. 240×296 vs 240×320 must be verified on the panel | no | — |

## 2. SWD / path to the target XIAO (p. 6, "XIAO MODULE Interface")

The path is direct: ESP32-S3 pin → **0R resistor** → net → pogo/pad connector. **No level shifter and no series resistor other than 0R.** Logic is 3V3 (both ESP32 and target pins).

| ESP32 signal | Net on the XIAO interface | Via | Verified | Source |
|---|---|---|---|---|
| IO40 (label `JTAG/TDO`) | `XIAO_SWDIO` | R75 0R | yes | p. 6 |
| IO39 (label `JTAG/TCK`) | `XIAO_SWDCLK` | R46 0R | yes | p. 6 |
| IO41 (label `JTAG/TDI`) | `XIAO_3V3/MTCK` | R44 0R | yes (net name read from the schematic; what is physically on the XIAO pad is unverified) | p. 6 |
| IO42 (label `JTAG/TMS`) | `XIAO_BOOT/MTMS` | R45 0R | yes (as above) | p. 6 |
| **IO47** | `XIAO_RST/EN` – **target nRESET**, directly without a resistor | — | yes | p. 5 pin 37 (`SOC_IO47_XIAO_RST/EN`), p. 6 J21 pin 2, J2 pin 6 |
| IO45 | not connected (NC cross on the pin); this firmware: the port sampler's VSYNC (kept low — a strapping pin, VDD_SPI) | — | yes | p. 5 U4 |
| IO46 | not connected (NC cross); this firmware: the port sampler's 4 MHz PCLK loop (LEDC out → LCD_CAM in) | — | yes | p. 5 U4 |

Target connectors: J21 (6-pin, `CA62-POGO-6PIN`, top view: pins 1–3 on the D0..D6 side from USB-C down, pins 6–4 on the 5V..D7 side from USB-C down): 1 SWDIO, 2 RST/EN (IO47), 3 BOOT/MTMS (IO42), 4 `XIAO_3V3/MTCK` (IO41), 5 GND (routed to net XIAO_5V−), 6 SWDCLK. The same is brought out on J2 pins 5–7 (SWDIO, RST/EN, BOOT/MTMS) and J5 pins 5–7 (GND, SWDCLK, MTCK). The two 4-pin pogo rows J19/J20 (XIAO Plus D11–D18) go only to the external expansion headers J2/J5 pins 1–4, not to the Mate's MCU.

**Verified J21 ↔ XIAO ESP32-S3 bottom pads** (from `XIAO_ESP32S3_V1.3_SCH_260115.pdf` and `XIAO_ESP32-S3_Sense_back_pinout.png`, flipped to top view): all 6 pogo pins align 1:1 with TP1–TP6, with crossed GPIO numbers:

| Mate ESP32-S3 | Mate J21 | XIAO ESP32-S3 pad | XIAO GPIO | Sense expansion board (B2B J3) |
|---|---|---|---|---|
| IO40 | pin 1 (`XIAO_SWDIO`) | `MTDI` (TP3) | GPIO41 | `PDM_DATA` (mic output) |
| IO47 | pin 2 (`XIAO_RST/EN`) | `EN` (TP6) | EN | — |
| IO42 | pin 3 (`XIAO_BOOT/MTMS`) | `MTMS` (TP2) | GPIO42 | `PDM_CLK` (mic clock) |
| IO41 | pin 4 (`XIAO_3V3/MTCK`) | `MTCK` (TP5) | GPIO39 | `CAM_SCL` (I2C pull-up) |
| GND (`XIAO_5V−`) | pin 5 | `GND` (TP1) | GND | — |
| IO39 | pin 6 (`XIAO_SWDCLK`) | `MTDO` (TP4) | GPIO40 | `CAM_SDA` (I2C pull-up) |

Note: the signals are named JTAG vs SWD (ESP32-S3 pins MTDO/MTCK/MTDI/MTMS); for an SWD target the ones actually used are SWDIO (IO40), SWCLK (IO39), nRESET (IO47). TDI/TDO for a JTAG target: TDI=IO41, TMS=IO42 according to the ESP32 labels; **TDO does not exist as a separate net** (IO40 is either SWDIO or TDO, not both).

## 3. INA228 (p. 7, U6 INA228AQDGSRQ1)

| Item | Value | Verified | Source |
|---|---|---|---|
| I²C bus | I2C1: SDA=IO4, SCL=IO3, pull-up 4.7K to +3V3 (R87–R90 on p. 5) | yes | p. 7 U6; p. 5 "IIC BUS" |
| Address | A1=GNDA, A0=SCL → TI table: 1000011 = **0x43** | yes | p. 7 U6 pins 1, 2, address table |
| ALERT | `/ALERT` (pin 3) → **IO6** (`SOC_IO6_I2C/Alert`), pull-up R103 10K to +3V3, active LOW | yes | p. 7; p. 5 pin 11 |
| INA228 supply | VS+ from `ADC_3V3` (analog 3.3 V from LM27762, see 4) | yes | p. 7 |
| Inputs | VIN+ via R19 10R, VIN− via R20 10R, filter C33 100nF + C9 10nF + C53/C52 4.7uF; VBUS (pin 8) via R62 0R to `XIAO_5V+` (measures the target voltage) | yes | p. 7 |
| ADC range | From notes in the schematic: ±163.84 mV (ADCRANGE=0) and ±40.96 mV; the notes are however outdated (see 4) | partially | p. 7 grey box |

## 4. Auto-range (p. 7, bottom)

**Topology:** the shunt is in the **ground (low-side)** branch of the target. The target gets `XIAO_5V+` from the 5 V USB, its ground (`XIAO_5V−`) returns through the shunt network to `GNDA`. The INA228 measures the voltage across this network (VIN+ = `XIAO_5V−` side, VIN− = `GNDA`).

Shunt network between `XIAO_5V−` and `GNDA` (all branches in parallel):

| Branch | Components | Switched by | Source |
|---|---|---|---|
| A (always) | **R102 10R 0.1 %** | fixed | p. 7 |
| B | R149 1R 1 % + R147 100mR 1 % + **Q8** (DMP2035U-7, P-MOS) to GNDA | Q8 = signal `1MOS` (via R127 47R) | p. 7 |
| C | R126 68mR 1 % + **Q3** (DMP2035U-7, P-MOS, labelled "Rds=40mΩ") to GNDA | Q3 = signal `2MOS` (via R96 47R) | p. 7 |

**What drives the MOSFETs:** no GPIO, but **analog hardware logic**. The difference `XIAO_5V−` vs `GNDA` is processed by buffers U16, U17 (OPA333), and a differential amplifier U9 (OPA333) biased from U18 (0.3 V: R108 100K / R109 10K from ADC_3V3, TP42). The output (TP30/TP31) goes to two comparators with hysteresis: **U19** (thresholds from R111 7.32K/R113 5.23K, R134, R119 9.09K, C8) → `1MOS`; **U15** (R114 44.2K/R118 3.9K, R135, R123 3.57K, C6) → `2MOS`. The comparators are powered from −2V / ADC_3V3, so the output swings −2…3.3 V and switches the gates of the P-MOS Q8/Q3. I did not compute the exact thresholds in A (not verified numerically); notes in the schematic: "1MOS conduction I≥8 mA, 2MOS conduction I≥136 mA".

**MOS1/MOS2 for the MCU:** `SOC_IO16_1MOS_Sign` and `SOC_IO15_2MOS_Sign` are **inputs** to the ESP32 – N-MOSFETs Q6 / Q7 (LN237N3T5G, gate from 1MOS/2MOS via 47R) with a 4.7K pull-up to +3V3 (R124/R97) convert the −2…3.3 V logic to 3V3 and invert it. From this (derived from the topology, not measured) IO16=1 ⇔ Q8 on, IO15=1 ⇔ Q3 on, which matches what stock does. Source: p. 7 Q6, Q7, R22, R30, R124, R97; p. 5 pins 21/22 (GPIO15 = `2MOS_Sign`, GPIO16 = `1MOS_Sign`).

**Check against stock FW** (`DisplayContext.h::updateShuntOfINA`): resistors from the table, Rds(on) of Q8 estimated the same as the label at Q3 (40 mΩ; there is none for Q8 in the schematic, unverified):

| (MOS1,MOS2) | Stock | From the resistors in the schematic | Matches? |
|---|---|---|---|
| (0,0) | 9.936290 Ω, max 7 mA | R102 = 10 Ω (0.1 %) | partially – 0.6 % difference (tolerance, leakage of the off FETs; stock is probably calibrated) |
| (1,0) | 1.023875 Ω, max 139.4 mA | 10 ‖ (1 + 0.1 + 0.04) = 1.023 Ω (without Rds(on) it would be 0.991 Ω) | yes (with Rds(on) 40 mΩ) |
| (1,1) | 0.1075482 Ω, max 1.5 A | R126 + Rds(on) of Q3 = 0.108 Ω for the branch alone; all three branches in parallel give ≈ 0.098 Ω | partially – stock matches branch C only, deviation from the full parallel ≈ 9 % (stock values are probably empirical) |

Limit consistency: 7 mA × 9.94 Ω ≈ 70 mV, 139.4 mA × 1.024 Ω ≈ 143 mV, 1.5 A × 0.1075 Ω ≈ 161 mV, i.e. all within ±163.84 mV (ADCRANGE=0). The 2MOS threshold in the schematic (≥136 mA) matches stock's 139.4 mA limit. The schematic states "Maximum range of current measurement = 1 A", stock 1.5 A.

**Outdated annotations in the schematic (do not rely on them):** the grey box on p. 7 mentions "SOC_IO12_Change_R" (IO12 is now LCD SCK) and a 0.5 Ω shunt and ±40.96 mV ranges. No GPIO switches the range.

Analog supply: U7 LM27762DSSR (p. 7) from `VBUS_5V`, EN permanently on → `ADC_3V3` ≈ +3.33 V (R132 105K / R133 59K) and −2 V (≈ −1.99 V); IO5 `SOC_IO5_Bias voltage` is an analog tap on the bias node/U18 (R84 10K) – ADC reading possible; I did not investigate what stock uses IO5 for.

## 5. Powering the target XIAO

| Item | Value | Verified | Source |
|---|---|---|---|
| Switching target 5 V | **Not possible in software.** `XIAO_5V+` = `VBUS_5V` via R150 0R and Q2 (CJ2305, P-MOS) with a PNP pair U12A/U12B (BC856S) and R14/R16 10K to GND; the gate of Q2 is permanently pulled to GND through these resistors, **no GPIO**. It is reverse-current protection, permanently on. D19 (Schottky) is not populated (DNP) | yes | p. 6 Q2, U12, R14, R16, D19 |
| Block diagram vs. schematic | P. 3 draws "POWER SWITCH ← GPIO" before the sampling resistor; no such GPIO net was found in sheets p. 5–7 | yes (absence) | p. 3 vs. 5–7 |
| Measurement | Current is measured in the **ground** branch (ch. 4), the target voltage via R62 → VBUS of the INA228 | yes | p. 7 |
| Target 3V3 | The schematic shows the net `X_3V3` (J8 pin 3 / J4 pin 3) as a pass-through of 3V3 from the XIAO; the Debug Mate **neither powers nor measures** it. The target is powered by its own regulator from 5 V | partially (from the drawn nets) | p. 6 J8, J4 |
| Max. current | F1 2A (DC6V) on VBUS; 3V3 buck U3 SGM61030 up to 3 A; Q2 4.1 A | yes | p. 5 F1, U3; p. 6 Q2 |
| Grove 5 V | `Grove_VCC` = `VBUS_5V` via Q4 (CJ3407, P-MOS) + PNP pair U11, permanently on (FB2 600R not populated) | yes | p. 6 Q4, U11, FB2 |

## 6. EEPROM (p. 6, U14)

| Item | Value | Verified | Source |
|---|---|---|---|
| Type | **FT24C08A-KLR-T** (FMD) = 8 kbit = 1 KB (p. 4 says "8KB", meaning kbit; matches the 1 KB in AGENTS) | yes | p. 6 U14; p. 3, 4 |
| Bus | I2C0: SDA=IO1, SCL=IO2 (via 0R R143/R144), pull-up 4.7K to +3V3 (p. 5) | yes | p. 6, p. 5 |
| Address | The schematic says "7bit Address: 0xA0" – that is actually the 8-bit write address, the 7-bit one is **0x50**. The 24C08 occupies 0x50–0x53 (4 pages of 256 B) – standard 24C08 behavior, the FT24C08A datasheet was **not read** | partially | p. 6 |
| **WP** | Pin 5 `WP` is **pulled to +3V3 via R86 10K** (R98 10K pull-down is DNP – crossed out). Test point TP26 on WP. **WP = HIGH ⇒ hardware write protection active** (assuming standard 24Cxx behavior where WP=VCC protects the whole memory; not verified from the FT24C08A datasheet) | yes (wiring), partially (protection scope) | p. 6 R86, R98, TP26 |
| Pins | SCL, SDA, GND, WP, VCC (5-pin), C35 100nF on VCC | yes | p. 6 |

## 7. LEDs (p. 7)

| Item | Value | Verified | Source |
|---|---|---|---|
| Drive | 2× **74HC595PW** (U1, U2) cascaded: U1 Q7S (pin 9) → U2 DS. DATA=IO9 (DS), STCP/latch=IO8, SHCP/clock=IO7 (via 0R R91–R93). /OE to GND, /MR via R8 10K to +3V3 | yes | p. 7 U1, U2; p. 5 pins 12–14 |
| Supply | `+3.3V_LED` = +3V3 via ferrite FB4 120R | yes | p. 7 FB4 |
| Indicator LEDs | **22 yellow** LEDs LED2–LED23 (anodes via 1K each, cathodes GND). They are grouped by baud rate: 4800, 9600, 19200, 38400, 57600 with 2 LEDs each; 115200, 230400, 460800, 921600 with 3 LEDs each = 22. Each group has its own 595 output: U1 Q1–Q7 (Q0 not connected, cross) and U2 Q0, Q1 → 9 outputs | yes | p. 7 "Indicator LEDS" |
| Backlight LEDs | **14 yellow** LEDs LED25–LED38 (anodes to +3.3V_LED, 1K per LED), cathodes joined to the drain of Q1 (CJ2302, N-MOS), gate = `En_blacklight` = **U2 Q7** via R10 510K (R9 510K pull-down, C18 4.7uF) | yes | p. 7 "Backlight LEDS"; U2 pin 7 |
| Total | 22 + 14 = **36 LEDs** (matches "36 LEDs" in AGENTS). The block diagram on p. 3 says "x24" and "x12" – does not match the LED count in the schematic | yes | p. 3 vs. p. 7 |
| Why 2 bytes | The chain has only **16 bits** in use: U1 (7 used bits Q1–Q7) + U2 (Q0, Q1 = baud LEDs, Q7 = backlight). So not all 36 LEDs have their own bit – the baud groups of 2–3 LEDs share an output and the 14 backlight LEDs share one MOSFET. Stock therefore correctly sends `shiftOut` ×2 | yes | p. 7 |
| Bit order | The byte shifted second goes to U1, the first to U2. The exact bit→baud LED map in stock: `DisplayContext::updateBaudLED`, not read | no | — |

## 8. Encoder, buttons, UART (p. 5, 6)

| Item | Value | Verified | Source |
|---|---|---|---|
| Encoder | SW2 ECCD11-17/4.5-18P18: A=**IO18** (`PWM/A`), B=**IO17** (`PWM/B`), common C to GND; pull-ups 10K to +3V3 (R121, R41), C49/C46 10nF, ESD D11/D12. The encoder push switch is not connected in the schematic | yes | p. 5 SW2 |
| BOOT | K1 TC-00100A on IO0, R104 1K pull-up to +3V3, C2 10nF, ESD D6 | yes | p. 5 |
| Reset | K3 → net `RUN` = CHIP_PU, R5 10K pull-up, C1 1uF, D5 ESD; TP4 | yes | p. 5 |
| UART0 | ESP32 IO43 = TX, IO44 = RX → mux U8 (TS5A23157RSER); pins COM1 = IO43 (via R77 0R), COM2 = IO44 (via R78 0R) | yes | p. 6 U8 |
| Mux IO48 | IN1+IN2 = IO48 (`SOC_IO48_UART/Switch`). TS5A23157: IN=LOW → NC (COM↔NC), HIGH → NO. NC → XIAO D7_RX / D6_TX (crossed T/R, via 51R R28/R29); NO → Grove (`Grove_Uart/TX`, `/RX`, via R79 51R / R80 0R). **IO48 = LOW → XIAO, HIGH → Grove** (confirmed by stock `FunctionUartState.cpp`) | yes | p. 6 U8 box "swap T/R" / "same T/R" |
| Grove | J10 4P 2.0mm: 1 Grove_RX, 2 Grove_TX, 3 Grove_VCC (5 V), 4 GND; BSS138 level shifter (Q9, Q10) 3V3 ↔ 5 V (10K pull-ups to +3V3 and Grove_VCC), ESD D7–D9 | yes | p. 6 J10, Q9, Q10 |

## 9. Flash, PSRAM, USB

| Item | Value | Verified | Source |
|---|---|---|---|
| MCU | **ESP32-S3R8 (bare chip, U4)**, 40 MHz crystal X2. Not a module. The 8 MB OPI PSRAM is in the package (pins IO33–IO37 are taken by PSRAM, marked X) | yes | p. 5 U4, X2 |
| Flash | **ZB25VQ64CSJG** (U5, Zbit), 64 Mbit = **8 MB**, QSPI on SPICS0/SPICLK/SPID/SPIQ/SPIWP/SPIHD (IO26–IO32 via 0R), supply `VDD_SPI` | yes | p. 5 U5; p. 3 |
| USB | USB-C (USB2, USB2.0 Type-C): D− = **IO19** (`USB_DN`), D+ = **IO20** (`USB_DP`), via 0R R3/R6, ESD (D2/D3/D4, TPD1E10B06 and ESDPSA0402V05), CC1/CC2 5.1K to GND (R1 and the corresponding one on CC2), VBUS via fuse F1 2A. Pin→GPIO read from the net label names on pins 25/26 | yes | p. 5 USB2, U4 pins 25, 26 |
| **Antenna** | **None.** U4 pin 1 `LNA_IN` (the only RF pin) is marked not connected (X) — no antenna, no matching network, no connector. Measured: WiFi associates only through leakage at −93…−97 dBm 2 m from the AP (the host sees the same AP at full signal); small pings pass, 1400 B pings lose ~87 %, a 1.5 MB OTA upload times out. BLE probe (NimBLE, +20 dBm, host adapter in the same room): legacy 1M advertising never received, LE Coded advertising received at −88…−90 dBm. WiFi/BLE need an antenna added to pin 1 (hardware mod) | yes (schematic + measured) | p. 5 U4 pin 1 |

### Antenna mod (documented, not done)

Not done (2026-12-06): the pin is practically unreachable with a soldering iron. Kept here in case it is ever revisited.

- **Location of pin 1** (from photos of this unit): U4 sits on the target side of the board, **under the plugged-in target XIAO** (between the pogo pins and the two header sockets). With the "ESP32-S3" marking readable, pin 1 is the **top-left corner, first pin of the left side**; the 40 MHz crystal X2 is just above the chip slightly left of centre (XTAL pins 53/54), and the cluster of small passives at the top-left corner is the VDD3P3/VDDA decoupling (C59–C64, L3; pins 2/3, 55/56). No trace or via leaves pin 1 — the only attachment point is the QFN pad itself (0.4 mm pitch).
- **RF supply is complete** (L3 2 nH + C59–C64 on VDD3P3), only the antenna path is missing.
- **Matching**: Espressif staff on esp32.com give S11 of ESP32-S3 `LNA_IN` as ≈ 35 Ω; against 50 Ω that is ≈ 0.2 dB mismatch loss, so a direct connection without a π network is acceptable (no VNA available anyway).
- **Procedure if ever done**: unpowered, target XIAO removed; tack a ≤ 3 mm enamelled 0.1–0.15 mm wire to pin 1, solder a 1.13 mm U.FL pigtail centre to it (not to the chip, to avoid levering the pad) and the shield to the nearest GND (a decoupling cap end — find with a continuity tester against the USB-C shell); glue the coax down; route it left between the passives and the left header socket, out of the XIAO area; a 2.4 GHz FPC antenna stuck inside the upper ABS housing away from the display and the target XIAO (or a bare 31 mm λ/4 coax end). **Check pin 1 ↔ pin 2 (VDD3P3, 3.3 V) for a solder bridge** — it would put DC into the LNA input.
- **Expected result**: similar mods on other bare-pin ESP32-S2/S3 boards report −70 dBm or +10 dB; anything around −60…−70 dBm would make OTA and BLE 1M usable.
- **Prior art**: nothing published for the Debug Mate (stock repo issues, reviews — the stock FW does not use the radio). Related: Elektor Labs "ESP32-S3-Zero antenna mod", mischianti.org forum (dipole soldered to the LNA side of a lost matching cap).

## 10. Other findings for FW

| Item | Finding | Verified | Source |
|---|---|---|---|
| Free GPIOs | **IO45, IO46** (NC; used internally by the port sampler, see above), **IO13** (only the label `LCD/TE`, not connected on J3). IO33–IO37 taken by OPI PSRAM, IO26–IO32 by flash | yes | p. 5 U4, p. 6 J3 |
| IO assignment (summary) | 0 BOOT; 1/2 EEPROM I2C0; 3/4 INA228 I2C1; 5 Bias voltage (analog); 6 INA228 ALERT; 7/8/9 595 SHCP/STCP/DATA; 10/11/12/14 LCD CS/MOSI/SCK/DC; 15/16 2MOS/1MOS (inputs); 17/18 encoder B/A; 19/20 USB; 21 LCD RST; 38 LCD BL; 39/40/41/42 SWDCLK/SWDIO/MTCK/MTMS; 43/44 UART0; 47 target nRESET; 48 UART mux | yes | p. 5 |
| Voltages | Logic 3V3 (buck U3 SGM61030, 3.32 V, max 3 A); 5 V from USB-C; analog part ADC_3V3 ≈ 3.33 V and −2 V (LM27762). The target XIAO uses 3V3 logic (direct connection without a level shifter) | yes | p. 5, 7 |
| Test points | TP1 (+3V3), TP7 (VBUS), TP4 (RUN), TP26 (EEPROM WP), TP27/TP28/TP15/TP17/TP47 (LCD), TP20–22 (595), TP30–TP37, TP42, TP43 (analog part), TP9/TP23/TP24/TP25 (XIAO_5V±, VBUS) | yes | p. 5–7 |
| Headers J4/J5/J8 (2×11 header) | Break out D0–D18 of the XIAO, `5V+`, `5V−`, `X_3V3`; these are not ESP32-S3 GPIOs | partially | p. 6 |

## Discrepancies with AGENTS.md / stock FW

1. **Target nRESET is not IO45 but IO47** (`SOC_IO47_XIAO_RST/EN`). AGENTS.md (and stock `DAP_config.h`, "PIN_nRESET 45, not use now") states 45; **IO45 is not connected (NC) in the schematic**. Likewise IO46 (stock `PIN_LED_*` = 46) is NC.
2. **TDO=42, TDI=41 (AGENTS)**: in the schematic IO42 is labelled `JTAG/TMS` → net `XIAO_BOOT/MTMS`, IO41 `JTAG/TDI` → net `XIAO_3V3/MTCK`, IO40 (`JTAG/TDO`) serves as SWDIO. There is no separate TDO. SWDIO=40 and SWCLK=39 match. Stock DAP_config (`PIN_TDO 42 // MTMS`) names the same thing differently.
3. **Shunt "68 mΩ" (AGENTS INA228 row and point 2 "SHUNT_CAL 68 mΩ")**: 68 mΩ is only R126 in one of the branches; the real shunt is a switched network of 10 Ω / ≈1.02 Ω / ≈0.1 Ω (R102 10R, R149 1R+R147 100mR, R126 68mR + Rds(on) of Q3). Also, nothing is "switched by a GPIO" – the switching is done by analog HW logic (comparators U19/U15), the MCU only reads IO16/IO15.
4. **Stock auto-range constants**: (0,0) and (1,0) match the resistors (10 Ω; 10 ‖ 1.14 Ω), (1,1) = 0.1075 Ω matches only the R126+Rds(on) branch, the parallel of all branches gives ≈ 0.098 Ω (≈ 9 % difference).
5. **EEPROM**: AGENTS does not mention that WP is tied in HW to +3V3 via R86 10K (R98 DNP) – writes are therefore also blocked in HW; it is also good to know in case someone were to pull WP low (TP26).
6. **MCU**: stock `4_Hardware/README.md` speaks of an "XIAO ESP32-S3 module"; the schematic has a bare ESP32-S3R8 chip + external QSPI flash ZB25VQ64CSJG (8 MB). AGENTS "8 MB flash, 8 MB OPI PSRAM" matches.
7. **Target power**: AGENTS does not address it; the block diagram (p. 3) hints at "POWER SWITCH ← GPIO", but the schematic has only a permanently-on Q2 (anti-backflow), the target's 5 V cannot be switched off in software.
8. **LEDs**: AGENTS "36 LEDs" matches (22 indicator + 14 backlight), but the block diagram says 24 + 12; control is only 16 bits (2 bytes) because the LEDs are in groups. IO13 as `LCD/TE` is only a label, not connected.
9. **Display resolution**: the schematic states neither the controller nor 240×296/240×320 – remains unverified (stock 240×320).
10. **Outdated notes in the schematic**: `SOC_IO12_Change_R`, 0.5 Ω shunt, ±40.96 mV; the sheet is named "RP2350&Type C Power IN" in the index (p. 1) (there is no RP2350 in it).
11. **INA228 ALERT** = IO6 (AGENTS does not state it) and **IO5 = Bias voltage** (analog tap) – they are not in the AGENTS table.
