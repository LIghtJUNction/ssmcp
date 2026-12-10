//! Apply launch overrides to source copies, never to the editor or the file system.
use std::{borrow::Cow, path::Path};

use toml_edit::{DocumentMut, Item};

use super::{edit_table, key_parts, parse_value, source_owner};
use crate::{
    Result,
    config::{Config, sources::Snapshot},
};

#[derive(Clone, Default)]
pub(crate) struct Overrides(Vec<(Vec<String>, Item)>);

impl Overrides {
    pub(crate) fn push(&mut self, assignment: &str) -> Result<()> {
        let (key, value) = assignment
            .split_once('=')
            .ok_or("--set expects KEY=VALUE")?;
        let key = key_parts(key)?;
        let bare = !value.trim().is_empty()
            && !value.trim_start().starts_with(['"', '\'', '[', '{'])
            && !value.contains(['\r', '\n']);
        let value = match parse_value(value, false) {
            Err(_) if bare => parse_value(value, true)?,
            result => result?,
        };
        self.0.push((key, value));
        Ok(())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn apply<'a>(&self, path: &Path, raw: &'a Snapshot) -> Result<Cow<'a, Snapshot>> {
        let mut snapshot = Cow::Borrowed(raw);
        for (key, value) in &self.0 {
            // Use the same ownership rules as config set. Keep each mount in
            // its original file and position, including keys inside inline tables.
            let owner = if snapshot.fragments.is_empty() {
                None
            } else {
                source_owner(path, &snapshot, key)?
            };
            let candidate = snapshot.to_mut();
            let text = candidate
                .fragments
                .iter_mut()
                .find(|(source, _)| Some(source.as_path()) == owner.as_deref())
                .map_or(&mut candidate.contents, |(_, text)| text);
            let mut document = text.parse::<DocumentMut>().map_err(|error| {
                crate::config::document_error(owner.as_deref().unwrap_or(path), text, error.span())
            })?;
            edit_table(document.as_table_mut(), key, Some(value.clone()))?;
            *text = document.to_string();
        }
        Ok(snapshot)
    }

    pub(crate) fn load_file(&self, path: &Path, raw: &Snapshot) -> Result<Config> {
        Config::load_file_snapshot(path, self.apply(path, raw)?.as_ref())
    }
}
