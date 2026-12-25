//! Configuration: which LEDs are the indicators, and what colours to use.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::moza::Rgb;
use crate::wire::DEFAULT_PORT;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Serial port of the MOZA base. Empty means find it by USB id.
    pub port: String,

    /// Where to listen for the plugin.
    pub listen: String,

    /// LED index of the left indicator button, 1-14. Zero means unmapped.
    pub left_button: u8,

    /// LED index of the right indicator button, 1-14. Zero means unmapped.
    pub right_button: u8,

    /// Colour while the lamp is lit.
    pub blink: [u8; 3],

    /// Colour during the dark half of the flash. Black reads as a real blink;
    /// a dim amber reads as a glow that pulses.
    pub dark: [u8; 3],

    /// Colour to return the buttons to when nothing is indicating. This should
    /// be whatever the buttons normally look like on your wheel — `ets-to-moza
    /// read` prints the current values.
    pub rest: [u8; 3],
}

impl Default for Config {
    fn default() -> Self {
        Config {
            port: String::new(),
            listen: format!("127.0.0.1:{DEFAULT_PORT}"),
            left_button: 0,
            right_button: 0,
            // Amber, because that is what the lamp it mirrors actually is.
            blink: [255, 110, 0],
            dark: [0, 0, 0],
            rest: [255, 255, 255],
        }
    }
}

impl Config {
    pub fn blink(&self) -> Rgb {
        Rgb(self.blink[0], self.blink[1], self.blink[2])
    }

    pub fn dark(&self) -> Rgb {
        Rgb(self.dark[0], self.dark[1], self.dark[2])
    }

    pub fn rest(&self) -> Rgb {
        Rgb(self.rest[0], self.rest[1], self.rest[2])
    }

    pub fn listen_addr(&self) -> Result<SocketAddr> {
        self.listen
            .parse()
            .map_err(|e| Error::Config(format!("listen = {:?} is not an address: {e}", self.listen)))
    }

    /// Both indicator LEDs, or `Unmapped` if `identify` has not been run.
    pub fn buttons(&self) -> Result<(u8, u8)> {
        if self.left_button == 0 || self.right_button == 0 {
            return Err(Error::Unmapped);
        }
        Ok((self.left_button, self.right_button))
    }

    /// Where the config lives: `./ets-to-moza.toml` if present, else the
    /// platform config directory.
    pub fn path() -> PathBuf {
        let local = PathBuf::from("ets-to-moza.toml");
        if local.exists() {
            return local;
        }
        config_dir().join("ets-to-moza.toml")
    }

    pub fn load(path: &Path) -> Result<Config> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text)
                .map_err(|e| Error::Config(format!("{}: {e}", path.display()))),
            // No file yet is not a problem: the defaults are usable for
            // everything except `run`, which needs the button mapping and says
            // so plainly.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(Error::Config(format!("{}: {e}", path.display()))),
        }
    }

    /// Write a commented config, creating parent directories as needed.
    pub fn write_template(path: &Path, from: &Config) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }

        let text = format!(
            "# ets-to-moza — flashes the MOZA wheel's indicator button LEDs in step\n\
             # with the blinkers in Euro Truck Simulator 2 / American Truck Simulator.\n\
             \n\
             # Serial port of the MOZA base. Leave empty to find it by USB id.\n\
             port = \"{port}\"\n\
             \n\
             # Where to listen for the in-game plugin.\n\
             listen = \"{listen}\"\n\
             \n\
             # Which LED index each indicator button is, 1-14.\n\
             # Run `ets-to-moza identify` to find these — they differ per wheel.\n\
             left_button = {left}\n\
             right_button = {right}\n\
             \n\
             # Colour while the lamp is lit.\n\
             blink = [{b0}, {b1}, {b2}]\n\
             \n\
             # Colour for the dark half of the flash.\n\
             dark = [{d0}, {d1}, {d2}]\n\
             \n\
             # Colour to restore when nothing is indicating.\n\
             # `ets-to-moza read` prints what the buttons are set to now.\n\
             rest = [{r0}, {r1}, {r2}]\n",
            port = from.port,
            listen = from.listen,
            left = from.left_button,
            right = from.right_button,
            b0 = from.blink[0], b1 = from.blink[1], b2 = from.blink[2],
            d0 = from.dark[0], d1 = from.dark[1], d2 = from.dark[2],
            r0 = from.rest[0], r1 = from.rest[1], r2 = from.rest[2],
        );

        std::fs::write(path, text)?;
        Ok(())
    }
}

fn config_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("ets-to-moza");
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            return PathBuf::from(xdg).join("ets-to-moza");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".config").join("ets-to-moza");
        }
    }
    PathBuf::from(".")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_round_trip() {
        let text = toml::to_string(&Config::default()).unwrap();
        let parsed: Config = toml::from_str(&text).unwrap();
        assert_eq!(parsed.left_button, 0);
        assert_eq!(parsed.blink(), Rgb(255, 110, 0));
    }

    #[test]
    fn unmapped_buttons_are_refused() {
        let mut config = Config::default();
        assert!(config.buttons().is_err());

        config.left_button = 3;
        assert!(config.buttons().is_err(), "one side mapped is still unusable");

        config.right_button = 4;
        assert_eq!(config.buttons().unwrap(), (3, 4));
    }

    #[test]
    fn a_typo_in_a_key_is_an_error_not_a_silent_default() {
        let result: std::result::Result<Config, _> = toml::from_str("left_buton = 3");
        assert!(result.is_err(), "unknown keys must not be ignored");
    }

    #[test]
    fn template_is_valid_config() {
        let dir = std::env::temp_dir().join("ets-to-moza-config-test");
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("ets-to-moza.toml");

        Config::write_template(&path, &Config::default()).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.rest(), Rgb(255, 255, 255));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_falls_back_to_defaults() {
        let loaded = Config::load(Path::new("/nonexistent/ets-to-moza.toml")).unwrap();
        assert_eq!(loaded.left_button, 0);
    }
}
