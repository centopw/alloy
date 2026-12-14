use crate::context::EngineContext;
use crate::error::EngineError;
use crate::router::{CommandGroup, GroupHandler, command_name};
use alloy_protocol::{EngineCommand, EngineResponse};
use alloy_theme::{ThemeLoader, ThemeResolver};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::PoisonError;

/// Handler for theme and settings operations (`CommandGroup::Settings`).
///
/// Owned by stream: `theme-runtime`
/// Provides a complete vertical slice for theme management and user preferences.
#[derive(Default)]
pub struct SettingsHandler;

impl SettingsHandler {
    pub fn new() -> Self {
        Self
    }

    /// Returns the directory that holds user theme files.
    ///
    /// Release builds read only `<data_dir>/themes`, so files placed in a working directory or
    /// named by an environment variable cannot inject CSS. Debug builds also honour the
    /// development locations from `dev_themes_dir`.
    pub(crate) fn themes_dir(ctx: &EngineContext) -> Option<PathBuf> {
        if let Some(dev) = Self::dev_themes_dir() {
            return Some(dev);
        }
        let dir = ctx.data_dir.join("themes");
        dir.is_dir().then_some(dir)
    }

    /// Development-only theme locations: `ALLOY_THEMES_DIR`, then `packages/themes` in the
    /// current directory or an ancestor.
    #[cfg(debug_assertions)]
    fn dev_themes_dir() -> Option<PathBuf> {
        if let Ok(dir) = std::env::var("ALLOY_THEMES_DIR") {
            let path = PathBuf::from(dir);
            if path.is_dir() {
                return Some(path);
            }
        }
        let mut current = std::env::current_dir().ok()?;
        loop {
            let themes_path = current.join("packages/themes");
            if themes_path.is_dir() {
                return Some(themes_path);
            }
            if !current.pop() {
                return None;
            }
        }
    }

    #[cfg(not(debug_assertions))]
    fn dev_themes_dir() -> Option<PathBuf> {
        None
    }

    /// Helper to check if a file is a JSON or JSONC theme file.
    fn is_theme_file(path: &std::path::Path) -> bool {
        path.extension()
            .is_some_and(|ext| ext == "json" || ext == "jsonc")
    }

    /// Theme ids become registry keys and CSS selector fragments, so keep them to a plain slug.
    pub(crate) fn is_valid_theme_id(id: &str) -> bool {
        !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    }

    /// Loads every readable theme file in the themes directory. Files with an invalid id or
    /// that fail to parse are skipped with a warning.
    fn load_workspace_themes(ctx: &EngineContext) -> Vec<alloy_theme::Theme> {
        let Some(themes_dir) = Self::themes_dir(ctx) else {
            return Vec::new();
        };
        let Ok(entries) = fs::read_dir(&themes_dir) else {
            return Vec::new();
        };
        entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| Self::is_theme_file(path))
            .filter_map(|path| match ThemeLoader::load_from_path(&path) {
                Ok(theme) if Self::is_valid_theme_id(&theme.id) => Some(theme),
                Ok(theme) => {
                    tracing::warn!(path = %path.display(), id = %theme.id, "skipping theme with invalid id");
                    None
                }
                Err(e) => {
                    tracing::warn!(path = %path.display(), error = %e, "skipping unreadable theme");
                    None
                }
            })
            .collect()
    }

    /// Lists all available themes (built-in + workspace themes).
    async fn list_themes(&self, ctx: &EngineContext) -> Result<Vec<(String, String)>, EngineError> {
        let mut themes = vec![
            ("alloy-light".into(), "Alloy Light".into()),
            ("alloy-dark".into(), "Alloy Dark".into()),
            ("alloy-amoled".into(), "Alloy AMOLED".into()),
        ];

        for theme in Self::load_workspace_themes(ctx) {
            // Avoid duplicates if a workspace theme overrides a builtin
            if !themes.iter().any(|(id, _)| id == &theme.id) {
                themes.push((theme.id, theme.name));
            }
        }

        themes.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(themes)
    }

    /// Resolves a theme and returns its CSS variables scoped.
    async fn get_theme(&self, ctx: &EngineContext, id: &str) -> Result<String, EngineError> {
        if !Self::is_valid_theme_id(id) {
            return Err(EngineError::invalid_argument(format!(
                "Invalid theme id '{}'",
                id
            )));
        }

        let workspace = Self::load_workspace_themes(ctx);
        Self::resolve_theme_css(id, &workspace)
    }

    fn resolve_theme_css(
        id: &str,
        workspace: &[alloy_theme::Theme],
    ) -> Result<String, EngineError> {
        let mut resolver = ThemeResolver::new();
        for theme in workspace {
            resolver.register(theme.clone());
        }

        // Resolve the requested theme
        let theme = match id {
            "alloy-light" => alloy_theme::alloy_light(),
            "alloy-dark" => alloy_theme::alloy_dark(),
            "alloy-amoled" => alloy_theme::alloy_amoled(),
            _ => workspace
                .iter()
                .find(|theme| theme.id == id)
                .cloned()
                .ok_or_else(|| EngineError::not_found(format!("Theme '{}' not found", id)))?,
        };

        let resolved = resolver.resolve(&theme).map_err(|e| {
            EngineError::invalid_argument(format!("Failed to resolve theme: {}", e))
        })?;

        Self::render_theme_css(id, &resolved)
    }

    fn render_theme_css(
        id: &str,
        resolved: &alloy_theme::ResolvedTheme,
    ) -> Result<String, EngineError> {
        // Format CSS scoped by theme ID, matching gen-css style
        let mut css = format!("[data-theme=\"{}\"] {{\n", resolved.id);
        for (var_name, value) in resolved.css_vars() {
            if !alloy_theme::is_valid_css_var_name(&var_name) {
                return Err(EngineError::invalid_argument(format!(
                    "Theme '{}' has an invalid CSS variable name {}",
                    id, var_name
                )));
            }
            if !alloy_theme::is_safe_css_value(&value) {
                return Err(EngineError::invalid_argument(format!(
                    "Theme '{}' has an unsafe value for {}",
                    id, var_name
                )));
            }
            css.push_str(&format!("  {}: {};\n", var_name, value));
        }
        css.push_str("}\n");

        Ok(css)
    }

    /// Gets settings.json from data_dir, or returns empty object if not present.
    pub(crate) fn get_settings_file(ctx: &EngineContext) -> Result<serde_json::Value, EngineError> {
        let settings_path = ctx.data_dir.join("settings.json");
        if !settings_path.exists() {
            return Ok(serde_json::json!({}));
        }

        let content = fs::read_to_string(&settings_path)
            .map_err(|e| EngineError::internal_error(format!("Failed to read settings: {}", e)))?;

        if content.trim().is_empty() {
            return Ok(serde_json::json!({}));
        }

        serde_json::from_str(&content)
            .map_err(|e| EngineError::internal_error(format!("Invalid settings JSON: {}", e)))
    }

    /// Runs a settings read-modify-write with the write lock held. The callback must not await:
    /// the lock is a `std::sync::Mutex` and everything it guards is synchronous file I/O. The
    /// lock lives on the context so the sync handler's writes exclude this handler's too.
    pub(crate) fn with_settings_lock<T>(
        ctx: &EngineContext,
        update: impl FnOnce() -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        // A panic elsewhere must not make settings permanently unwritable.
        let _guard = ctx
            .settings_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        update()
    }

    /// Writes settings.json to data_dir, creating parent directories if needed.
    ///
    /// The write goes to `settings.json.tmp`, is flushed to disk, and is then renamed over
    /// `settings.json`. A crash mid-write therefore leaves the previous readable file in place
    /// instead of a truncated one. Callers hold [`Self::with_settings_lock`], so the one temp path
    /// is never shared by two writers.
    pub(crate) fn write_settings_file(
        ctx: &EngineContext,
        settings: serde_json::Value,
    ) -> Result<(), EngineError> {
        fs::create_dir_all(&ctx.data_dir).map_err(|e| {
            EngineError::internal_error(format!("Failed to create data dir: {}", e))
        })?;

        let settings_path = ctx.data_dir.join("settings.json");
        let temp_path = ctx.data_dir.join("settings.json.tmp");
        let json_str = serde_json::to_string_pretty(&settings).map_err(|e| {
            EngineError::internal_error(format!("Failed to serialize settings: {}", e))
        })?;

        let write = || -> std::io::Result<()> {
            let mut file = fs::File::create(&temp_path)?;
            file.write_all(json_str.as_bytes())?;
            // Make sure the bytes are on disk before the rename replaces the readable file.
            file.sync_all()?;
            fs::rename(&temp_path, &settings_path)
        };
        if let Err(e) = write() {
            // Do not leave a half-written temp file behind when the rename or write failed.
            let _ = fs::remove_file(&temp_path);
            return Err(EngineError::internal_error(format!(
                "Failed to write settings: {}",
                e
            )));
        }

        Ok(())
    }
}

#[async_trait::async_trait]
impl GroupHandler for SettingsHandler {
    fn group(&self) -> CommandGroup {
        CommandGroup::Settings
    }

    async fn handle(
        &self,
        ctx: &EngineContext,
        cmd: EngineCommand,
    ) -> Result<EngineResponse, EngineError> {
        let name = command_name(&cmd);
        match cmd {
            EngineCommand::ListThemes => {
                let themes = self.list_themes(ctx).await?;
                Ok(EngineResponse::ThemesList { themes })
            }
            EngineCommand::GetTheme { id } => {
                let css = self.get_theme(ctx, &id).await?;
                Ok(EngineResponse::ThemeCss { css })
            }
            EngineCommand::SetActiveTheme { id } => {
                // Validate that the theme exists
                let _ = self.get_theme(ctx, &id).await?;

                // Store in settings
                Self::with_settings_lock(ctx, || {
                    let mut settings = Self::get_settings_file(ctx)?;
                    settings["active_theme"] = serde_json::Value::String(id);
                    crate::handlers::sync::note_layer_change(
                        &mut settings,
                        crate::support::now_ms(),
                    );
                    Self::write_settings_file(ctx, settings)
                })?;

                Ok(EngineResponse::ThemeSetActive)
            }
            EngineCommand::GetSettings => {
                let settings = Self::get_settings_file(ctx)?;
                let settings_json = serde_json::to_string(&settings).map_err(|e| {
                    EngineError::internal_error(format!("Failed to serialize settings: {}", e))
                })?;
                Ok(EngineResponse::SettingsRetrieved { settings_json })
            }
            EngineCommand::SetSetting { key, value_json } => {
                // Parse the value_json
                let value = serde_json::from_str(&value_json).map_err(|e| {
                    EngineError::invalid_argument(format!("Invalid JSON value: {}", e))
                })?;
                // Enabling the archive needs a folder that exists and is writable. Checked before
                // the write, so a rejected request leaves settings.json untouched and the UI can
                // show this exact message.
                if key == "archive" {
                    crate::archive::validate_enable(&value)?;
                }

                // Load, update, and save under the write lock, so concurrent commands cannot
                // lose each other's keys.
                Self::with_settings_lock(ctx, || {
                    let mut settings = Self::get_settings_file(ctx)?;
                    if let serde_json::Value::Object(obj) = &mut settings {
                        obj.insert(key.clone(), value);
                    } else {
                        return Err(EngineError::internal_error("Settings is not a JSON object"));
                    }
                    crate::handlers::sync::note_layer_change(
                        &mut settings,
                        crate::support::now_ms(),
                    );
                    Self::write_settings_file(ctx, settings)
                })?;

                // A toggle takes effect without a restart: enabling starts the writer (and its
                // backfill pass), disabling stops queuing new writes and keeps the files.
                if key == "archive" {
                    crate::archive::start_if_enabled(ctx);
                }

                Ok(EngineResponse::SettingSet { key })
            }
            _ => Err(EngineError::invalid_argument(format!(
                "Command '{}' does not belong to Settings group",
                name
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_theme::{ContrastReport, ResolvedTheme, ThemeMode};
    use std::collections::BTreeMap;

    fn custom_theme_with_override(key: &str, value: &str) -> alloy_theme::Theme {
        let mut theme = alloy_theme::alloy_dark();
        theme.id = "custom-test".into();
        theme.name = "Custom Test".into();
        theme.extends = Some("alloy-dark".into());
        let mut overrides = BTreeMap::new();
        overrides.insert(key.to_string(), value.to_string());
        theme.overrides = Some(overrides);
        theme
    }

    #[test]
    fn get_theme_rejects_invalid_override_key() {
        let theme = custom_theme_with_override("x:red;}body{display:none}/*a", "0");
        let err = SettingsHandler::resolve_theme_css("custom-test", &[theme])
            .expect_err("invalid override key must be rejected");
        assert!(
            err.message.contains("invalid override key"),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn get_theme_rejects_unsafe_override_value() {
        let theme = custom_theme_with_override("custom.panel_gap", "0; } body { display: none; }");
        let err = SettingsHandler::resolve_theme_css("custom-test", &[theme])
            .expect_err("unsafe CSS value must be rejected");
        assert!(
            err.message.contains("unsafe value"),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn get_theme_accepts_valid_override_key_and_value() {
        let theme = custom_theme_with_override("custom.panel_gap", "12px");
        let css = SettingsHandler::resolve_theme_css("custom-test", &[theme])
            .expect("valid custom theme must resolve");
        assert!(css.contains("[data-theme=\"custom-test\"] {"));
        assert!(css.contains("  --alloy-custom-panel-gap: 12px;\n"));
    }

    #[test]
    fn render_theme_css_rejects_invalid_css_var_name() {
        let mut tokens = BTreeMap::new();
        tokens.insert("bad:key;}body{color:red".into(), "#ffffff".into());
        let resolved = ResolvedTheme {
            id: "custom-test".into(),
            name: "Custom Test".into(),
            mode: ThemeMode::Dark,
            tokens,
            contrast_report: ContrastReport::new(),
        };
        let err = SettingsHandler::render_theme_css("custom-test", &resolved)
            .expect_err("invalid CSS variable name must be rejected");
        assert!(
            err.message.contains("invalid CSS variable name"),
            "unexpected error: {err:?}"
        );
    }
}
