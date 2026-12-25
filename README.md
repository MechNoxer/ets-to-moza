# ets-to-moza

Flashes the indicator button LEDs on a MOZA wheel in step with the blinkers in
Euro Truck Simulator 2 / American Truck Simulator.

Flick the stalk, and the LED under the blinker button flashes with it — in time
with the dashboard tell-tale, not on a timer of its own.

## It is two pieces, and you need both

| | What it is | Where it goes |
| --- | --- | --- |
| `ets_to_moza_telemetry.dll` / `.so` | A telemetry plugin | **Inside** the game |
| `ets-to-moza` | The daemon | Runs **next to** the game |

The plugin only *reports* the blinkers. The daemon is what actually drives the
LEDs. Installing the plugin alone does nothing visible, and the daemon has to
be running while you play.

## What you need

- A MOZA wheel base, powered on.
- A wheel with lit buttons. The **TSW** truck wheel has 14 addressable button
  LEDs; other wheels have fewer or none. `ets-to-moza read` tells you which
  your wheel answers for.
- ETS2 or ATS.

---

# Install — Windows

Use the ready-made package in [`dist/windows/`](dist/windows): the `.exe`, the
`.dll`, an `install.bat`, and a step-by-step `INSTALL.txt`. Zip that folder and
send it to testers; they need nothing else installed.

See [`dist/windows/INSTALL.txt`](dist/windows/INSTALL.txt) for the walkthrough.

# Install — Linux

### 1. Build

```sh
cargo build --release          # -> target/release/ets-to-moza
cd plugin && make both         # -> build/*.so and *.dll
```

### 2. Install the plugin into the game

**Which file you need depends on how the game runs, not on your OS.** Under
Proton the game is the Windows build, so a Linux machine running it through
Proton needs the **`.dll`**:

```sh
# Proton (most common on Linux):
make install-windows GAME_DIR="/path/to/Euro Truck Simulator 2"

# Native Linux build of the game:
make install         GAME_DIR="/path/to/Euro Truck Simulator 2"
```

Not sure which you are? If `steamapps/compatdata/227300` exists, you are on
Proton and want `install-windows`.

### 3. Check it loaded

Start the game, then look in the log for `ets-to-moza: indicator telemetry
active`.

```sh
# Proton:
grep -i ets-to-moza ~/".steam/steam/steamapps/compatdata/227300/pfx/drive_c/users/steamuser/Documents/Euro Truck Simulator 2/game.log.txt"
# Native:
grep -i ets-to-moza ~/"Documents/Euro Truck Simulator 2/game.log.txt"
```

### 4. Find your blinker LEDs

Every wheel numbers its LEDs differently and nothing reports which is which, so
this is done once, by eye. **Do it parked** — it writes to the wheel.

```sh
./target/release/ets-to-moza identify
```

It lights one LED at a time and waits. Type what lit up, press Enter. Each LED
is restored before the next, answers are saved to `led-map.txt`, and `q` stops
early without losing progress.

> On the MOZA TSW the indicators are **LED 7 (left)** and **LED 8 (right)**.

### 5. Configure

```sh
./target/release/ets-to-moza init     # prints where it wrote the config
```

Set `left_button` and `right_button` to your two numbers.

### 6. Test, then run

```sh
./target/release/ets-to-moza flash    # six amber blinks, no game needed
./target/release/ets-to-moza run      # leave running while you play
```

---

## Commands

| Command | Touches wheel? | What it does |
| --- | --- | --- |
| `run` | writes | The main mode: mirror the blinkers |
| `listen` | no | Show what the game reports |
| `read` | read-only | Current LED colours and brightness |
| `ports` | no | List USB serial ports, marking MOZA |
| `init` | no | Write a starter config |
| `identify` | writes | Light one LED at a time to map them |
| `flash` | writes | Blink the configured LEDs, no game needed |
| `set` | writes | Set one LED and leave it |

## Troubleshooting

**Check the two halves separately — don't debug both at once.**

```sh
ets-to-moza listen     # is the GAME reporting?
```

Turn the ignition on and work the indicators:

```
left [*]  right      electrics on     <- lamp lit
left  .   right      electrics on     <- stalk on, dark half of the flash
```

- Nothing at all → the plugin isn't loaded. Re-check step 2; under Proton the
  `.dll` must be in `bin/win_x64/plugins`.
- `key out` → turn the ignition on in the truck.

```sh
ets-to-moza read       # is the WHEEL responding?
```

- Errors → check the base is powered on, then `ets-to-moza ports`.
- Permission denied on Linux → install
  [Boxflat](https://github.com/Lawstorant/boxflat)'s udev rule, or add
  yourself to the group owning the port.

**LEDs don't flash but both checks pass** → `run` isn't running. It must be
running *while* you play.

## Config

`./ets-to-moza.toml` if present, otherwise `~/.config/ets-to-moza/` or
`%APPDATA%\ets-to-moza\`.

```toml
port = ""                  # serial port; empty = find it by USB id
listen = "127.0.0.1:27650"
left_button = 0            # LED index, 1-14; find with `identify`
right_button = 0
blink = [255, 110, 0]      # colour while the lamp is lit
dark = [0, 0, 0]           # colour for the dark half of the flash
rest = [255, 255, 255]     # colour when nothing is indicating
```

Set `dark` to a dim amber instead of black for a pulsing glow rather than a
hard blink. Set `rest` to whatever your buttons normally are — `read` prints
the current values.

## How it works

The plugin watches five telemetry channels and sends a 12-byte UDP datagram to
loopback whenever indicator state changes, plus a heartbeat four times a
second. The daemon receives that and writes LED colours to the base over its
USB CDC serial interface.

**Why UDP and not shared memory.** On Linux the game is very often the Windows
depot under Proton, and a Wine process cannot hand a shared-memory region to a
native Linux process. A loopback socket crosses that boundary regardless of
which side either end is on, and lets the daemon restart freely mid-game.

**Why it follows the lamp channel.** The game exposes both the logical stalk
state (`truck.lblinker`, true while engaged) and the lamp's flash phase
(`truck.light.lblinker`, which toggles). The LED follows the lamp, so it blinks
in exact lockstep with what is on screen — including the game's own timing and
any mod that changes it — rather than drifting out of phase.

## Behaviour worth knowing

- **The LEDs are always restored**: when the game exits, and when the daemon
  stops by Ctrl-C, `kill`, or a service manager (SIGINT/SIGTERM/SIGHUP). The
  plugin also sends a final packet on shutdown, so the LED returns the instant
  the game quits rather than after a timeout.
- **Writes are edge-triggered.** A colour is only sent when it actually
  changes: roughly three writes a second while indicating, none when idle.
- **Hazards** light both sides, since both lamps flash.
- **Key out** means no indicator — LEDs sit at `rest`.
- **Close Boxflat and MOZA Pit House** before `run`. They also write LED
  settings and will fight over them.

## The MOZA protocol

Not published by MOZA. Recovered from the command tables in
[Boxflat](https://github.com/Lawstorant/boxflat) (GPL-3.0), the reference
implementation for this hardware on Linux, then verified against a real base.

A frame is:

```text
7e | len | group | device | id... | payload... | checksum
     \_____ len = id.len() + payload.len() ______/
```

with the checksum `(13 + sum of every preceding byte) % 256`. Setting button
*n* is write group `63`, device `23`, id `[31, 1, 255, n-1]`, payload `R G B`.
The exact bytes a real base accepted are pinned as unit tests in
[`src/moza.rs`](src/moza.rs).

## Known unknowns

- **Whether a colour write is persisted to the wheel's flash is not
  established.** If it is, writing continuously could wear it; this is why
  writes are edge-triggered rather than sent every frame. The protocol has a
  `telemetry-button-colors` command (id `[25, 1]`, 20 bytes) that looks like the
  intended live-update path, but Boxflat never uses it and its payload format is
  undocumented. Reversing it would be the right fix if wear turns out to be real.
- **The Windows build has not touched a MOZA base on real Windows.** Verified
  so far: it builds, runs, parses arguments, enumerates ports, and receives and
  decodes the plugin's datagrams correctly (tested under Wine). Unverified: that
  the base enumerates as a `COM` port there and accepts these frames. It should
  — the device exposes a standard USB CDC interface, which Windows binds to
  `usbser.sys` — but "should" is doing real work in that sentence.

## Licence

MIT. The protocol tables this was derived from are GPL-3.0 in Boxflat; no
Boxflat code is included here.
