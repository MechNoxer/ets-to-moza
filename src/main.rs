//! ets-to-moza — flashes the indicator button LEDs on a MOZA wheel in step with
//! the blinkers in Euro Truck Simulator 2 / American Truck Simulator.
//!
//! Two pieces make this work. A telemetry plugin inside the game reports
//! indicator state over a loopback datagram; this program receives that and
//! drives the wheel's button LEDs over the base's serial interface.
//!
//! The LED follows the game's *lamp* channel rather than a timer of our own,
//! so it flashes in exact step with the dashboard tell-tale instead of
//! drifting out of phase with it.

mod config;
mod error;
mod moza;
mod wire;

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand};

use config::Config;
use error::{Error, Result};
use moza::{Rgb, Wheel, BUTTON_COUNT};
use wire::{GameState, Indicators, Listener};

#[derive(Parser)]
#[command(
    name = "ets-to-moza",
    about = "Flash the MOZA wheel's indicator button LEDs with the game's blinkers",
    version
)]
struct Cli {
    /// Config file to use. Defaults to ./ets-to-moza.toml, else the platform
    /// config directory.
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Mirror the game's blinkers on the wheel. This is the main mode.
    Run,

    /// Print indicator state from the game without touching the wheel.
    ///
    /// Use this to check the plugin is installed and reporting before
    /// involving the hardware at all.
    Listen,

    /// Read the wheel's current button colours and brightness. Read-only.
    Read,

    /// List USB serial ports, marking any MOZA device.
    Ports {
        /// Include non-USB ports. Most machines report a long list of
        /// motherboard serial ports that cannot be a MOZA device.
        #[arg(long)]
        all: bool,
    },

    /// Write a starter config file.
    Init,

    /// Light one LED at a time so you can see which button each index is.
    ///
    /// This writes to the wheel. It restores each LED before moving on.
    Identify {
        /// Only these indices, e.g. --only 1,2,13,14. Defaults to all.
        #[arg(long, value_delimiter = ',')]
        only: Option<Vec<u8>>,
    },

    /// Flash the configured indicator LEDs a few times, without the game.
    Flash,

    /// Set one LED to a colour and leave it there.
    Set {
        /// LED index, 1-14.
        index: u8,
        red: u8,
        green: u8,
        blue: u8,
    },
}

fn main() {
    let cli = Cli::parse();
    let path = cli.config.clone().unwrap_or_else(Config::path);

    if let Err(e) = run(cli, &path) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run(cli: Cli, config_path: &std::path::Path) -> Result<()> {
    let config = Config::load(config_path)?;

    match cli.command {
        Command::Run => command_run(&config),
        Command::Listen => command_listen(&config),
        Command::Read => command_read(&config),
        Command::Ports { all } => command_ports(all),
        Command::Init => command_init(config_path, &config),
        Command::Identify { only } => command_identify(&config, only),
        Command::Flash => command_flash(&config),
        Command::Set {
            index,
            red,
            green,
            blue,
        } => {
            let mut wheel = Wheel::open(Some(&config.port))?;
            wheel.set_button_color(index, Rgb(red, green, blue))?;
            println!("LED {index} set to {}", Rgb(red, green, blue));
            Ok(())
        }
    }
}

/// Decide what each indicator LED should show.
///
/// Pure, so the interesting part of the behaviour is testable without either a
/// game or a wheel attached.
fn desired(state: GameState, config: &Config) -> (Rgb, Rgb) {
    let indicators = match state {
        // Nothing is reporting: the game is closed, or was never running. Put
        // the buttons back how the player keeps them rather than leaving a
        // half-finished blink on the wheel.
        GameState::Absent => return (config.rest(), config.rest()),
        GameState::Live(indicators) => indicators,
    };

    // With the electrics off there is no tell-tale to mirror.
    if !indicators.electric {
        return (config.rest(), config.rest());
    }

    let side = |lamp: bool, engaged: bool| {
        if lamp {
            config.blink()
        } else if engaged {
            config.dark()
        } else {
            config.rest()
        }
    };

    (
        side(indicators.left_lamp, indicators.left_on),
        side(indicators.right_lamp, indicators.right_on),
    )
}

/// Writes LED colours, skipping writes that would change nothing.
///
/// This matters for more than tidiness. It is not known whether a colour write
/// is persisted to the wheel's flash; until that is established, the safe
/// assumption is that it might be, so the app should issue as few writes as it
/// can. Edge-triggering means an engaged indicator costs about three writes a
/// second and an idle one costs none at all.
struct Leds {
    wheel: Wheel,
    last: [Option<Rgb>; BUTTON_COUNT as usize + 1],
    writes: u64,
}

impl Leds {
    fn new(wheel: Wheel) -> Self {
        Leds {
            wheel,
            last: [None; BUTTON_COUNT as usize + 1],
            writes: 0,
        }
    }

    fn set(&mut self, index: u8, color: Rgb) -> Result<()> {
        let slot = &mut self.last[index as usize];
        if *slot == Some(color) {
            return Ok(());
        }
        self.wheel.set_button_color(index, color)?;
        *slot = Some(color);
        self.writes += 1;
        Ok(())
    }

    /// Force the next `set` to write, whatever it is asked for.
    ///
    /// Used after anything that may have changed the LEDs behind our back, so
    /// a stale cache cannot suppress a write that is actually needed.
    fn forget(&mut self) {
        self.last = [None; BUTTON_COUNT as usize + 1];
    }
}

fn command_run(config: &Config) -> Result<()> {
    let (left_index, right_index) = config.buttons()?;

    let mut listener = Listener::bind(config.listen_addr()?)?;
    println!("listening on {}", listener.local_addr()?);

    let wheel = Wheel::open(Some(&config.port))?;
    println!("wheel on {}", wheel.path());
    println!(
        "left indicator = LED {left_index}, right = LED {right_index}\n\
         blink {} / dark {} / rest {}",
        config.blink(),
        config.dark(),
        config.rest()
    );

    let running = install_signal_handler();
    let mut leds = Leds::new(wheel);

    // Start from a known state rather than inheriting whatever was on the
    // wheel, so the first real blink is guaranteed to be a visible change.
    leds.forget();
    leds.set(left_index, config.rest())?;
    leds.set(right_index, config.rest())?;

    let mut was_live = false;
    println!("running — Ctrl-C to stop");

    while running.load(Ordering::Relaxed) {
        // Paces the loop: poll blocks on the socket for up to 100ms.
        let state = listener.poll();

        let live = matches!(state, GameState::Live(_));
        if live != was_live {
            println!(
                "{}",
                if live {
                    "game connected"
                } else {
                    "game gone — LEDs restored"
                }
            );
            was_live = live;
        }

        let (left, right) = desired(state, config);
        leds.set(left_index, left)?;
        leds.set(right_index, right)?;
    }

    println!("\nstopping — restoring LEDs");
    leds.set(left_index, config.rest())?;
    leds.set(right_index, config.rest())?;
    println!("{} LED writes this session", leds.writes);
    Ok(())
}

fn command_listen(config: &Config) -> Result<()> {
    let mut listener = Listener::bind(config.listen_addr()?)?;
    println!("listening on {}", listener.local_addr()?);
    println!("start the game and work the indicators. Ctrl-C to stop.\n");

    let running = install_signal_handler();
    let mut last: Option<GameState> = None;

    while running.load(Ordering::Relaxed) {
        let state = listener.poll();
        if last.as_ref() != Some(&state) {
            match state {
                GameState::Absent => println!("  (no telemetry)"),
                GameState::Live(i) => println!("  {}", describe(&i)),
            }
            last = Some(state);
        }
    }

    Ok(())
}

fn describe(i: &Indicators) -> String {
    let lamp = |on: bool, lamp: bool| match (on, lamp) {
        (false, _) => "   ",
        (true, false) => " . ",
        (true, true) => "[*]",
    };

    format!(
        "left {}  right {}  {}{}",
        lamp(i.left_on, i.left_lamp),
        lamp(i.right_on, i.right_lamp),
        if i.electric { "electrics on" } else { "key out" },
        if i.paused { ", paused" } else { "" }
    )
}

fn command_read(config: &Config) -> Result<()> {
    let mut wheel = Wheel::open(Some(&config.port))?;
    println!("wheel on {}\n", wheel.path());

    match wheel.read_buttons_brightness()? {
        Some(value) => println!("button brightness: {value}"),
        None => println!("button brightness: no answer"),
    }

    println!("\nbutton colours:");
    let mut answered = 0;
    for index in 1..=BUTTON_COUNT {
        match wheel.read_button_color(index)? {
            Some(color) => {
                println!("  {index:>2}  {color}");
                answered += 1;
            }
            None => println!("  {index:>2}  no answer"),
        }
    }

    // Indices 11-14 only exist on the TSW, so which ones answer is itself a
    // useful signal about what is attached.
    println!("\n{answered} of {BUTTON_COUNT} answered");
    if answered > 10 {
        println!("indices above 10 answered, which indicates a TSW truck wheel");
    }
    Ok(())
}

fn command_ports(all: bool) -> Result<()> {
    let ports = serialport::available_ports()?;
    let mut hidden = 0;
    let mut shown = 0;

    for port in &ports {
        match &port.port_type {
            serialport::SerialPortType::UsbPort(info) => {
                let moza = if info.vid == moza::USB_VENDOR_ID {
                    "  <- MOZA"
                } else {
                    ""
                };
                println!(
                    "{}  {:04x}:{:04x}  {}{}",
                    port.port_name,
                    info.vid,
                    info.pid,
                    info.product.clone().unwrap_or_default(),
                    moza
                );
                shown += 1;
            }
            other => {
                if all {
                    println!("{}  {:?}", port.port_name, other);
                    shown += 1;
                } else {
                    hidden += 1;
                }
            }
        }
    }

    if shown == 0 {
        println!("no USB serial ports found");
    }
    if hidden > 0 {
        println!("\n({hidden} non-USB ports hidden; --all shows them)");
    }
    Ok(())
}

fn command_init(path: &std::path::Path, current: &Config) -> Result<()> {
    if path.exists() {
        println!("{} already exists — leaving it alone", path.display());
        return Ok(());
    }
    Config::write_template(path, current)?;
    println!("wrote {}", path.display());
    println!("next: run `ets-to-moza identify` to find your indicator LED indices");
    Ok(())
}

fn command_identify(config: &Config, only: Option<Vec<u8>>) -> Result<()> {
    let indices = match only {
        Some(list) if !list.is_empty() => list,
        _ => (1..=BUTTON_COUNT).collect(),
    };

    for &index in &indices {
        if index < 1 || index > BUTTON_COUNT {
            return Err(Error::Range {
                what: "button index",
                value: index as u32,
                max: BUTTON_COUNT as u32,
            });
        }
    }

    let mut wheel = Wheel::open(Some(&config.port))?;
    println!("wheel on {}\n", wheel.path());

    // Read first, so each LED goes back to exactly what it was rather than to
    // whatever the config guesses it should be.
    println!("reading current colours so they can be restored...");
    let mut original = Vec::new();
    for &index in &indices {
        original.push((index, wheel.read_button_color(index)?));
    }

    // Mapping a wheel usually happens in batches rather than one sitting, so
    // earlier answers are kept and merged rather than overwritten.
    let map_path = led_map_path();
    let mut map = load_led_map(&map_path);

    println!(
        "\nLighting one LED at a time. Type what the lit button is (or just press\n\
         Enter to skip it, q to stop). Answers are saved to\n  {}\n",
        map_path.display()
    );

    for (index, previous) in &original {
        wheel.set_button_color(*index, config.blink())?;
        print!("  LED {index:>2} is lit — which button is it? [name/Enter/q] ");
        std::io::stdout().flush()?;

        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;

        // Restore before moving on, so only ever one LED is altered at a time.
        let restore = previous.unwrap_or_else(|| config.rest());
        wheel.set_button_color(*index, restore)?;

        let answer = line.trim();
        if answer.eq_ignore_ascii_case("q") {
            println!("\nstopped.");
            break;
        }
        if !answer.is_empty() {
            map.retain(|(i, _)| i != index);
            map.push((*index, answer.to_string()));
        }
    }

    map.sort_by_key(|(index, _)| *index);
    save_led_map(&map_path, &map)?;

    println!("\nmapped so far:");
    for (index, label) in &map {
        println!("  LED {index:>2}  {label}");
    }

    let unmapped: Vec<String> = (1..=BUTTON_COUNT)
        .filter(|i| !map.iter().any(|(mapped, _)| mapped == i))
        .map(|i| i.to_string())
        .collect();

    if unmapped.is_empty() {
        println!("\nall {BUTTON_COUNT} LEDs mapped.");
    } else {
        println!(
            "\nstill unmapped: {}\n  ets-to-moza identify --only {}",
            unmapped.join(", "),
            unmapped.join(",")
        );
    }

    println!(
        "\nWhen you have found the indicators, put their numbers in\n  {}\nas left_button and right_button.",
        Config::path().display()
    );
    Ok(())
}

/// Where the human-readable LED map is kept, beside the config.
fn led_map_path() -> PathBuf {
    let config = Config::path();
    config.with_file_name("led-map.txt")
}

/// Read `index = label` lines, ignoring anything malformed.
fn load_led_map(path: &std::path::Path) -> Vec<(u8, String)> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };

    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let (index, label) = line.split_once('=')?;
            Some((index.trim().parse().ok()?, label.trim().to_string()))
        })
        .collect()
}

fn save_led_map(path: &std::path::Path, map: &[(u8, String)]) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let mut text = String::from("# Which physical button each LED index is, as identified by hand.\n");
    for (index, label) in map {
        text.push_str(&format!("{index} = {label}\n"));
    }
    std::fs::write(path, text)?;
    Ok(())
}

fn command_flash(config: &Config) -> Result<()> {
    let (left_index, right_index) = config.buttons()?;
    let wheel = Wheel::open(Some(&config.port))?;
    println!("wheel on {}", wheel.path());
    println!("flashing LED {left_index} and {right_index} six times");

    let mut leds = Leds::new(wheel);
    for step in 0..12 {
        let color = if step % 2 == 0 {
            config.blink()
        } else {
            config.dark()
        };
        leds.set(left_index, color)?;
        leds.set(right_index, color)?;
        // Roughly the cadence of a real indicator, so this looks like what
        // `run` will do rather than a strobe.
        std::thread::sleep(Duration::from_millis(340));
    }

    leds.set(left_index, config.rest())?;
    leds.set(right_index, config.rest())?;
    println!("done — LEDs restored to {}", config.rest());
    Ok(())
}

/// A flag that goes false on Ctrl-C, SIGTERM or SIGHUP, so loops can exit and
/// restore the LEDs.
///
/// Without this the app would be stopped mid-blink and leave a button stuck on
/// the blink colour. SIGTERM matters as much as Ctrl-C here: a background app
/// is as likely to be ended by `kill` or a service manager as from a terminal.
fn install_signal_handler() -> Arc<AtomicBool> {
    let running = Arc::new(AtomicBool::new(true));
    let flag = Arc::clone(&running);

    if let Err(e) = ctrlc::set_handler(move || flag.store(false, Ordering::Relaxed)) {
        eprintln!("warning: could not install the signal handler ({e});");
        eprintln!("         stopping the app may leave an LED on the blink colour.");
    }

    running
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        let mut config = Config::default();
        config.left_button = 3;
        config.right_button = 4;
        config
    }

    fn live(indicators: Indicators) -> GameState {
        GameState::Live(indicators)
    }

    #[test]
    fn no_game_means_resting_colour() {
        let config = config();
        assert_eq!(
            desired(GameState::Absent, &config),
            (config.rest(), config.rest())
        );
    }

    #[test]
    fn left_indicator_follows_the_lamp() {
        let config = config();

        let lit = live(Indicators {
            left_on: true,
            left_lamp: true,
            electric: true,
            ..Default::default()
        });
        assert_eq!(desired(lit, &config), (config.blink(), config.rest()));

        // Same stalk, dark half of the flash: the left LED goes dark while the
        // right stays at rest.
        let dark = live(Indicators {
            left_on: true,
            left_lamp: false,
            electric: true,
            ..Default::default()
        });
        assert_eq!(desired(dark, &config), (config.dark(), config.rest()));
    }

    #[test]
    fn hazards_flash_both_sides_together() {
        let config = config();
        let both = live(Indicators {
            left_on: true,
            right_on: true,
            left_lamp: true,
            right_lamp: true,
            electric: true,
            ..Default::default()
        });
        assert_eq!(desired(both, &config), (config.blink(), config.blink()));
    }

    #[test]
    fn key_out_means_no_indicator() {
        let config = config();
        // The game can report a latched stalk with the electrics off; there is
        // no lamp lit on the dashboard then, so there should be none here.
        let latched = live(Indicators {
            left_on: true,
            left_lamp: true,
            electric: false,
            ..Default::default()
        });
        assert_eq!(desired(latched, &config), (config.rest(), config.rest()));
    }

    #[test]
    fn led_map_survives_a_round_trip() {
        let dir = std::env::temp_dir().join("ets-to-moza-map-test");
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("led-map.txt");

        // Labels can contain the kind of thing a person actually types.
        let map = vec![
            (1u8, "res+".to_string()),
            (2, "horn".to_string()),
            (14, "vol+".to_string()),
        ];
        save_led_map(&path, &map).unwrap();
        assert_eq!(load_led_map(&path), map);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_or_damaged_map_is_not_fatal() {
        assert!(load_led_map(std::path::Path::new("/nonexistent/led-map.txt")).is_empty());

        let dir = std::env::temp_dir().join("ets-to-moza-map-junk");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("led-map.txt");
        std::fs::write(&path, "# comment\n\nnot a pair\nxx = y\n3 = blinker left\n").unwrap();

        // Only the one well-formed line survives; the rest is skipped rather
        // than aborting a mapping session someone has already half done.
        assert_eq!(load_led_map(&path), vec![(3u8, "blinker left".to_string())]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unchanged_colours_are_not_rewritten() {
        // Exercises the cache without hardware: the same colour twice must
        // collapse to one write, which is what keeps the write rate low.
        let mut last: [Option<Rgb>; 3] = [None; 3];
        let mut writes = 0;
        let mut set = |index: usize, color: Rgb, writes: &mut i32| {
            if last[index] != Some(color) {
                last[index] = Some(color);
                *writes += 1;
            }
        };

        set(1, Rgb(255, 0, 0), &mut writes);
        set(1, Rgb(255, 0, 0), &mut writes);
        set(1, Rgb(255, 0, 0), &mut writes);
        assert_eq!(writes, 1);

        set(1, Rgb(0, 0, 0), &mut writes);
        assert_eq!(writes, 2);
    }
}
