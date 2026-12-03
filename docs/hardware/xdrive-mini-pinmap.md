# MKS XDrive Mini — pin map

Source: [`docs/schematics/MKS ODRIVE MINI V1.0 Schematic.pdf`](../schematics/MKS%20ODRIVE%20MINI%20V1.0%20Schematic.pdf), MCU U2 = STM32F405RGT6 (LQFP64).

> 🔍 **Status: read from the schematic only.** The table still has to be cross-checked against ODrive v3.6 `board.h` and SimpleFOC `mks_xdrive_mini_firmware`, and confirmed on a real board. Until then, treat every row as unverified.

The net names match ODrive v3.6 (axis `M0`). The `M1_*` nets go to MCU pins but no second power stage is fitted on the Mini, so those pins are free.

## Power stage (motor M0)

| Function | Net | MCU pin | Peripheral / AF | Notes |
|---|---|---|---|---|
| Phase A high | M0_AH | PA8 (41) | TIM1_CH1 | → DRV8301 INH-A |
| Phase B high | M0_BH | PA9 (42) | TIM1_CH2 | → INH-B |
| Phase C high | M0_CH | PA10 (43) | TIM1_CH3 | → INH-C |
| Phase A low | M0_AL | PB13 (34) | TIM1_CH1N | → INL-A |
| Phase B low | M0_BL | PB14 (35) | TIM1_CH2N | → INL-B |
| Phase C low | M0_CL | PB15 (36) | TIM1_CH3N | → INL-C |
| Gate driver enable | EN_GATE | PB12 (33) | GPIO out | high = DRV8301 on |
| Gate driver fault | nFAULT | PD2 (54) | GPIO in / EXTI2 | open drain, active low |
| Overcurrent/temp warning | NOCTW | — | — | **not connected to the MCU** (DRV8301 pin 5 floating). Read OTW/OC warnings over SPI instead. |
| Power good | PWRGD | — | — | not connected |

- FETs: 6× NTMFS5C628NL, 2.2 Ω gate resistors.
- DRV8301 dead time: DTC pin via R5 = 18 kΩ to GND. 🔍 Look up the resulting dead time in the DRV8301 datasheet (roughly 100 ns, estimated). The DRV8301 also adds its own shoot-through protection.

## Current sensing

| Function | Net | MCU pin | ADC channel | Notes |
|---|---|---|---|---|
| Phase B current | M0_SO1 | PC0 (8) | ADC123_IN10 | DRV8301 SO1, shunt R17 (low side of phase B) |
| Phase C current | M0_SO2 | PC1 (9) | ADC123_IN11 | DRV8301 SO2, shunt R16 (low side of phase C) |

- Shunts: **0.5 mΩ, 1 %** (R16, R17). Phase A has **no** shunt, so reconstruct `Ia = −(Ib + Ic)`.
- Amplifier: DRV8301 internal, gain 10/20/40/80 V/V set over SPI. REF = AVCC (3.3 V), so the zero-current output sits at 1.65 V.
  Usable range ≈ ±1.65 V / (gain · 0.5 mΩ): gain 40 → ±82 A, gain 80 → ±41 A.
- RC filter on each output: 22 Ω + 2.2 nF (τ ≈ 48 ns).
- Low-side shunts, so sample when the low FETs are on (centre of the PWM period).

## Slow analog

| Function | Net | MCU pin | ADC channel | Scaling |
|---|---|---|---|---|
| Bus voltage | VBUS_S | PA6 (22) | ADC12_IN6 | R43 18 k / R44 1 k → V_bus = V_adc × 19 (270 pF filter). Full scale ≈ 62.7 V. |
| FET thermistor | M0_TEMP | PC5 (25) | ADC12_IN15 | NTC R36 10 k (from AVCC) + R38 3.3 k to GND: V = 3.3 · 3.3k / (3.3k + R_ntc). 🔍 β not specified. |
| AUX (brake) thermistor | AUX_TEMP | PA5 (21) | ADC12_IN5 | same divider as above (R32 / R34) |
| (unused) | M1_TMEP | PA4 (20) | ADC12_IN4 | M1 not fitted |

## Encoder (onboard AS5047P, U8) and SPI

| Function | Net | MCU pin | Peripheral / AF | Notes |
|---|---|---|---|---|
| SPI clock | SPI_SCK | PC10 (51) | SPI3_SCK (AF6) | shared: DRV8301, AS5047P, header J4 |
| SPI MISO | SPI_MISO | PC11 (52) | SPI3_MISO (AF6) | shared |
| SPI MOSI | SPI_MOSI | PC12 (53) | SPI3_MOSI (AF6) | shared |
| DRV8301 chip select | M0_nCS | PC13 (2) | GPIO out | PC13 can only sink 3 mA and is slow (backup domain). Fine for CS. |
| AS5047P chip select | GPIO_7 → GPIO_7_FLT | **PA15 (50)** | GPIO out | **Goes through an RC filter (R39 3.3 kΩ + C52 100 pF, τ ≈ 330 ns).** Allow ≥ 1 µs after asserting/deasserting CS. |
| M1 chip select | M1_NCS | PC14 (3) | — | unused |

- The **SPI bus is shared**. Both DRV8301 and AS5047P use SPI mode 1 (CPOL=0, CPHA=1), 16-bit frames. 🔍 Confirm clock limits (AS5047P ≤ 10 MHz, DRV8301 ≤ 10 MHz).
- The AS5047P ABI/UVW outputs are not connected. Use SPI only.

## External encoder header J5 (GH1.25-5P)

| Pin | Signal | MCU pin | Notes |
|---|---|---|---|
| 1 | 5V | — | |
| 2 | M0_ENC_Z | PC9 (40) | 3.3 k pull-up to 3V3 |
| 3 | M0_ENC_B | PB5 (57) | TIM3_CH2, 3.3 k pull-up |
| 4 | M0_ENC_A | PB4 (56) | TIM3_CH1, 3.3 k pull-up |
| 5 | GND | — | |

## Brake resistor (AUX)

| Function | Net | MCU pin | Peripheral / AF |
|---|---|---|---|
| AUX low | AUX_L | PB10 (29) | TIM2_CH3 |
| AUX high | AUX_H | PB11 (30) | TIM2_CH4 |

A small half-bridge driver (U5) drives two NTMFS5C628NL FETs to the brake resistor connector. Same scheme as ODrive v3.6. **TIM2 is therefore reserved, and embassy-time uses TIM4.**

## CAN

| Function | Net | MCU pin | Peripheral / AF |
|---|---|---|---|
| CAN RX | CAN_R | PB8 (61) | CAN1_RX (AF9) |
| CAN TX | CAN_D | PB9 (62) | CAN1_TX (AF9) |

- Transceiver: SN65HVD232 (3.3 V) on board.
- Termination: R18 120 Ω, enabled by **jumper J1**.
- Connector J3 (GH1.25-2P) carries only CAN_H / CAN_L, with **no GND pin**. Extension nodes need a common ground some other way.

## USB, debug, boot

| Function | MCU pin | Notes |
|---|---|---|
| USB D− | PA11 (44) | OTG_FS, USB-C connector, ESD array U9 (🔍 part number) |
| USB D+ | PA12 (45) | |
| SWDIO | PA13 (46) | |
| SWCLK | PA14 (49) | |
| BOOT0 | pin 60 | push button S2 → 3V3 (DFU: hold BOOT, tap RESET) |
| NRST | pin 7 | push button S1, 10 k pull-up, 100 nF |
| HSE | PH0/PH1 | **8 MHz crystal** X1, 12 pF load caps ✅ (matches `board.rs`) |

## Free / header GPIOs

| Net | MCU pin | Header | Notes |
|---|---|---|---|
| GPIO_1 → GPIO_1_FLT | PA0 (14) | J6-6 | 3.3 k + 100 pF filter |
| GPIO_2 → GPIO_2_FLT | PA1 (15) | J6-5 | 3.3 k + 100 pF filter |
| GPIO_3 | PA2 (16) | J6-4 | unfiltered, **used as heartbeat** (no user LED on board) |
| GPIO_4 | PA3 (17) | J6-3 | unfiltered |
| GPIO_5 | PC4 (24) | — | no header found |
| GPIO_6 → GPIO_6_FLT | PB2 (28) | J4-2 | 3.3 k + 100 pF; PB2 is also BOOT1 |
| GPIO_8_FLT | PB3 (55) | — | |
| M1_* (unused second axis) | PA7, PB0, PB1, PC6–PC8, PC2, PC3, PC14, PC15, PB6, PB7 | — | free |

Headers: J4 (GH1.25-6P): 3V3, GPIO_6, SCK, MISO, MOSI, GND. J6 (GH1.25-6P): GND, 5V, GPIO_4, GPIO_3, GPIO_2, GPIO_1.

**There is no MCU-controlled LED.** The only LED is the power indicator. Phase 0 "LED blinks" uses GPIO_3 (PA2) instead.

## Timer allocation (proposed)

| Timer | Use |
|---|---|
| TIM1 | Motor PWM (centre-aligned, complementary, triggers ADC injected conversions) |
| TIM2 | Brake resistor PWM (CH3/CH4) |
| TIM3 | External ABZ encoder (optional) |
| TIM4 | embassy-time driver |
| TIM8 | free (M1 PWM on ODrive) |
