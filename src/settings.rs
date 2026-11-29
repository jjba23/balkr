// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The bar's own settings: a Scheme file read by this program.
//!
//! A run can also be handed a snapshot ([`crate::document`]); a bar that is
//! started by the session reads its own Scheme.  This module is that path, and
//! it needs no other program:
//! libguile evaluates `$XDG_CONFIG_HOME/balkr/settings.scm` (or `--config PATH`),
//! `(balkr config)` builds the alists, and [`crate::bar::BarSettings::from_alist`]
//! turns them into the engine's types.
//!
//! A missing settings file is not an error: a bar with nothing configured draws
//! one clock on the right.  A file that raises is reported and the bar keeps
//! what it has, exactly as a rejected snapshot does.

use std::path::{Path, PathBuf};

use crate::bar::BarSettings;
use crate::document::{BarDocument, Document};
use crate::guile::{Guile, GuileError};
use crate::menuapps::{self, MenuSources};
use crate::style;

/// The settings file a bar reads when no path is given.
pub fn default_config_path() -> PathBuf {
    config_directory().join("balkr/settings.scm")
}

/// `$XDG_CONFIG_HOME`, or `~/.config` when it is unset.
pub fn config_directory() -> PathBuf {
    if let Some(directory) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(directory);
    }

    if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(home).join(".config");
    }

    PathBuf::from(".")
}

/// The directories `(balkr config)` may live in, most specific first.
///
/// Only paths the user or the installer chose: a packaged bar must not load
/// whatever happens to sit beside the caller.
pub fn scheme_paths() -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    if let Some(directory) = std::env::var_os("BALKR_SCHEME_DIR").filter(|value| !value.is_empty())
    {
        candidates.push(PathBuf::from(directory));
    }

    if let Ok(executable) = std::env::current_exe()
        && let Some(bin) = executable.parent()
        && let Some(prefix) = bin.parent()
    {
        candidates.push(prefix.join("share/guile/site/3.0"));
    }

    // A development build finds the checkout's own Scheme, which is where the
    // language is written; a packaged build never has this path.
    #[cfg(debug_assertions)]
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scheme"));

    candidates.push(PathBuf::from("/usr/share/guile/site/3.0"));

    let mut paths = Vec::new();

    for candidate in candidates {
        let directory = std::fs::canonicalize(&candidate).unwrap_or(candidate);

        if directory.is_dir() && !paths.contains(&directory) {
            paths.push(directory);
        }
    }

    paths
}

/// A Guile runtime with the bar's configuration language on its load path.
pub struct Settings {
    guile: Guile,
}

impl Settings {
    pub fn open() -> Result<Self, String> {
        let guile = Guile::init(&scheme_paths()).map_err(|error| describe("start", error))?;

        Ok(Self { guile })
    }

    /// The global-menu corpus this program ships, read through the same Guile
    /// runtime as the configuration.
    ///
    /// The dictionary and the Orbit corpus are data in `(balkr menudict)` and
    /// `(balkr orbit)`, re-exported by `(balkr menu)`.  A module that is missing
    /// or raises is returned as an error; the caller logs it and draws the bar
    /// with an empty corpus rather than refusing to start.
    pub fn menu_sources(&self) -> Result<MenuSources, String> {
        let (dictionary, orbit) = self
            .guile
            .menu_corpus()
            .map_err(|error| describe("read the menu corpus", error))?;

        Ok(MenuSources {
            dictionary: menuapps::dictionary_from_scheme(&dictionary),
            orbit: menuapps::orbit_from_scheme(&orbit),
            ..MenuSources::default()
        })
    }

    /// Read `config` and return the bars it describes, ready to draw.
    pub fn read(&self, config: &Path) -> Result<Document, String> {
        if !config.is_file() {
            return Err(format!("no settings file at {}", config.display()));
        }

        self.guile
            .load(config)
            .map_err(|error| describe(&format!("read {}", config.display()), error))?;

        let values = self
            .guile
            .bars()
            .map_err(|error| describe("read the bars", error))?;
        let mut bars: Vec<BarSettings> = values
            .iter()
            .filter_map(|value| match value {
                crate::bar::SchemeValue::Alist(entries) => Some(BarSettings::from_alist(entries)),
                _ => None,
            })
            .collect();

        if bars.is_empty() {
            bars.push(BarSettings::default());
        }

        Ok(document_for(bars, config))
    }
}

/// The bar a configuration-less program draws: one clock, on the right.
pub fn default_document(config: &Path) -> Document {
    let mut bar = BarSettings::default();

    bar.right.push(crate::bar::ModuleSpec {
        kind: "clock".to_owned(),
        options: Default::default(),
    });

    document_for(vec![bar], config)
}

/// The snapshot shape the rest of the program already knows, built from a
/// configuration the bar evaluated itself.  The stylesheet is the bar's own
/// standalone skin.
fn document_for(bars: Vec<BarSettings>, config: &Path) -> Document {
    let ids = style::unique_widget_ids(&bars);

    Document {
        // A bar that reads Scheme is its own source, so there is no host
        // generation to speak of; every read is the current one.
        generation: 0,
        whelk: format!("balkr {}", crate::VERSION),
        config: config.display().to_string(),
        bars: bars
            .iter()
            .enumerate()
            .map(|(index, bar)| {
                let widget_id = ids
                    .get(index)
                    .cloned()
                    .unwrap_or_else(|| "balkr-main".to_owned());

                BarDocument {
                    host_css: style::base_css(&widget_id, bar),
                    widget_id,
                    settings: bar.clone(),
                }
            })
            .collect(),
    }
}

fn describe(what: &str, error: GuileError) -> String {
    format!("could not {what}: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_config_path_is_under_the_config_directory() {
        let path = default_config_path();

        assert!(path.ends_with("balkr/settings.scm"));
    }

    #[test]
    fn a_configuration_less_bar_draws_one_clock() {
        let document = default_document(Path::new("/nonexistent/settings.scm"));
        let bar = &document.bars[0];

        assert_eq!(document.bars.len(), 1);
        assert_eq!(bar.widget_id, "balkr-main");
        assert_eq!(bar.settings.right.len(), 1);
        assert_eq!(bar.settings.right[0].kind, "clock");
        assert!(bar.host_css.contains("balkr-main"));
    }

    #[test]
    fn the_scheme_paths_never_include_the_working_directory() {
        for path in scheme_paths() {
            assert!(path.is_absolute(), "{} is relative", path.display());
        }
    }
}
