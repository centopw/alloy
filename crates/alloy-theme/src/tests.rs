use crate::builtin::{alloy_amoled, alloy_dark, alloy_light};
use crate::color::Color;
use crate::loader::ThemeLoader;
use crate::resolver::ThemeResolver;
use crate::schema::*;

#[test]
fn test_color_parsing_and_luminance() {
    let black = Color::parse("#000000").unwrap();
    let white = Color::parse("#ffffff").unwrap();

    assert_eq!(black.relative_luminance(), 0.0);
    assert!((white.relative_luminance() - 1.0).abs() < 0.001);

    // WCAG contrast ratio for black on white is 21:1
    let ratio = black.contrast_ratio(&white);
    assert!((ratio - 21.0).abs() < 0.01);

    // Identical colors have contrast 1:1
    let gray = Color::parse("#808080").unwrap();
    assert!((gray.contrast_ratio(&gray) - 1.0).abs() < 0.001);
}

#[test]
fn test_color_parsing_formats() {
    // 3-digit hex
    assert!(Color::parse("#fff").is_ok());
    // 4-digit hex with alpha
    assert!(Color::parse("#fff8").is_ok());
    // 6-digit hex
    assert!(Color::parse("#18181b").is_ok());
    // 8-digit hex with alpha
    assert!(Color::parse("#18181b80").is_ok());
    // rgb()
    assert!(Color::parse("rgb(24, 24, 27)").is_ok());
    // rgba()
    assert!(Color::parse("rgba(24, 24, 27, 0.5)").is_ok());

    // Bad colors
    assert!(Color::parse("not-a-color").is_err());
    assert!(Color::parse("#12").is_err());
    assert!(Color::parse("#12345").is_err());
    assert!(Color::parse("#gggggg").is_err());
}

#[test]
fn test_rejection_of_unknown_keys() {
    let bad_json = r#"{
        "schema_version": 1,
        "id": "bad-theme",
        "name": "Bad Theme",
        "author": "Tester",
        "version": "1.0.0",
        "mode": "light",
        "unexpected_key": "should fail",
        "tokens": {}
    }"#;
    let err = ThemeLoader::load_from_str(bad_json);
    assert!(
        err.is_err(),
        "Expected deserialization error on unknown key"
    );

    let bad_token_json = r#"{
        "schema_version": 1,
        "id": "bad-tokens",
        "name": "Bad Tokens",
        "author": "Tester",
        "version": "1.0.0",
        "mode": "dark",
        "tokens": {
            "unknown_category": {}
        }
    }"#;
    assert!(ThemeLoader::load_from_str(bad_token_json).is_err());
}

#[test]
fn test_rejection_of_bad_colors() {
    let resolver = ThemeResolver::new();
    let mut theme = alloy_light();
    theme.id = "bad-color".into();
    if let Some(color) = &mut theme.tokens.color
        && let Some(text) = &mut color.text
    {
        text.primary = Some("invalid-hex-code".into());
    }
    let res = resolver.resolve(&theme);
    assert!(res.is_err());
}

#[test]
fn test_jsonc_comments_allowed() {
    let jsonc = r##"{
        // This is a single-line comment
        "schema_version": 1,
        "id": "jsonc-theme",
        "name": "JSONC Theme",
        "author": "Alloy",
        "version": "0.1.0",
        /* This is a multi-line
           comment block */
        "mode": "dark",
        "tokens": {
            "color": {
                "background": "#000000", // Trailing line comment
            },
        }, // Trailing comma allowed in JSONC
    }"##;
    let theme = ThemeLoader::load_from_str(jsonc).expect("JSONC should parse cleanly");
    assert_eq!(theme.id, "jsonc-theme");
    assert_eq!(theme.mode, ThemeMode::Dark);
}

#[test]
fn test_builtin_themes_resolve_and_pass_contrast() {
    let resolver = ThemeResolver::new();

    let light = resolver
        .resolve(&alloy_light())
        .expect("alloy-light resolves");
    assert!(
        light.contrast_report.passes_aa,
        "alloy-light must pass WCAG AA"
    );
    // Copper Fluent (Preview D): cool grey-white canvas, white borderless cards, deep dark canvas.
    assert_eq!(light.get("color.surface.canvas"), Some("#eceef2"));
    assert_eq!(light.get("color.surface.panel"), Some("#ffffff"));
    assert_eq!(light.get("color.accent.fill"), Some("#e8a66a"));
    assert_eq!(light.get("color.text.on_accent"), Some("#17191c"));
    assert_eq!(light.get("color.bubble.own.background"), Some("#e8a66a"));
    assert_eq!(light.get("color.bubble.own.text"), Some("#17191c"));
    assert_eq!(light.get("color.bubble.other.background"), Some("#f2f4f7"));
    assert_eq!(light.get("color.source.telegram"), Some("#269bd0"));
    assert_eq!(light.get("color.source.messenger"), Some("#0866FF"));
    assert_eq!(light.get("icon.stroke_width"), Some("1.75"));
    assert_eq!(light.get("layout.message_style"), Some("bubble"));

    let dark = resolver
        .resolve(&alloy_dark())
        .expect("alloy-dark resolves");
    assert!(
        dark.contrast_report.passes_aa,
        "alloy-dark must pass WCAG AA: {:?}",
        dark.contrast_report.failures()
    );
    assert_eq!(dark.get("color.surface.canvas"), Some("#111316"));
    assert_eq!(dark.get("color.surface.panel"), Some("#1c1f24"));
    assert_eq!(dark.get("color.bubble.own.background"), Some("#e8a66a"));
    assert_eq!(dark.get("color.bubble.own.text"), Some("#17191c"));
    assert_eq!(dark.get("color.bubble.other.background"), Some("#252931"));
    let amoled = resolver
        .resolve(&alloy_amoled())
        .expect("alloy-amoled resolves");
    assert!(
        amoled.contrast_report.passes_aa,
        "alloy-amoled must pass WCAG AA: {:?}",
        amoled.contrast_report.failures()
    );
    assert_eq!(amoled.get("color.surface.canvas"), Some("#000000"));
}

#[test]
fn test_contrast_failure_detection_on_poor_theme() {
    let resolver = ThemeResolver::new();
    let mut poor = alloy_light();
    poor.id = "intentionally-poor".into();

    // Gray text on gray background (#777777 on #888888 -> contrast ratio ~ 1.3:1)
    if let Some(color) = &mut poor.tokens.color {
        if let Some(surface) = &mut color.surface {
            surface.canvas = Some("#888888".into());
        }
        if let Some(text) = &mut color.text {
            text.primary = Some("#777777".into());
        }
    }

    let resolved = resolver.resolve(&poor).expect("Resolves syntactically");
    assert!(
        !resolved.contrast_report.passes_aa,
        "Intentionally poor theme must fail AA"
    );
    let failures = resolved.contrast_report.failures();
    assert!(!failures.is_empty(), "Must list failing pairs");
    assert!(failures.iter().any(|f| f.name == "text_primary_on_canvas"));
}

#[test]
fn test_extends_and_deep_merge() {
    let mut resolver = ThemeResolver::new();

    let child_json = r##"{
        "schema_version": 1,
        "id": "my-custom-child",
        "name": "Custom Child",
        "author": "Community",
        "version": "1.0.0",
        "mode": "dark",
        "extends": "alloy-dark",
        "tokens": {
            "color": {
                "accent": {
                    "primary": "#ff007f"
                }
            },
            "layout": {
                "message_style": "gutter"
            }
        },
        "overrides": {
            "custom.token": "custom-val"
        }
    }"##;

    let child = ThemeLoader::load_from_str(child_json).unwrap();
    resolver.register(child.clone());

    let resolved = resolver.resolve(&child).expect("Child must resolve");

    // Inherited from alloy-dark base
    assert_eq!(resolved.get("color.surface.canvas"), Some("#111316"));
    assert_eq!(
        resolved.get("typography.font_family.sans"),
        Some("'Inter Variable', Inter, system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif")
    );

    // Overridden by child
    assert_eq!(resolved.get("color.accent.primary"), Some("#ff007f"));
    assert_eq!(resolved.get("layout.message_style"), Some("gutter"));

    // Overrides map applied
    assert_eq!(resolved.get("custom.token"), Some("custom-val"));
}

#[test]
fn test_css_vars_snapshot_assertion() {
    let resolver = ThemeResolver::new();
    let light = resolver.resolve(&alloy_light()).unwrap();
    let css = light.to_css_vars();

    // Verify root block structure
    assert!(css.starts_with(":root {\n"));
    assert!(css.ends_with("}\n"));

    // Verify stable token paths converted to CSS variables
    assert!(css.contains("  --alloy-color-surface-canvas: #eceef2;\n"));
    assert!(css.contains("  --alloy-color-text-primary: #17191c;\n"));
    assert!(css.contains("  --alloy-color-accent-primary: #8a501d;\n"));
    assert!(css.contains("  --alloy-color-accent-fill: #e8a66a;\n"));
    assert!(css.contains("  --alloy-typography-font-family-sans: 'Inter Variable', Inter, system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif;\n"));
    assert!(css.contains("  --alloy-typography-size-sm: 13px;\n"));
    assert!(css.contains("  --alloy-typography-size-base: 14px;\n"));
    assert!(css.contains("  --alloy-spacing-density: normal;\n"));
    assert!(css.contains("  --alloy-radii-sm: 6px;\n"));
    assert!(css.contains("  --alloy-radii-md: 12px;\n"));
    assert!(css.contains("  --alloy-radii-xl: 20px;\n"));
    assert!(css.contains("  --alloy-radii-2xl: 20px;\n"));
    assert!(css.contains("  --alloy-icon-stroke-width: 1.75;\n"));
    assert!(css.contains("  --alloy-layout-message-style: bubble;\n"));
    assert!(css.contains("  --alloy-layout-avatar-shape: circle;\n"));
}

#[test]
fn test_keybindings_loader() {
    let array_json = r#"[
        { "key": "mod+k", "command": "quick_switcher.open" },
        { "key": "enter", "command": "composer.send", "when": "composer_focused" }
    ]"#;
    let bindings = ThemeLoader::load_keybindings_from_str(array_json).unwrap();
    assert_eq!(bindings.len(), 2);
    assert_eq!(bindings[0].key, "mod+k");
    assert_eq!(bindings[0].command, "quick_switcher.open");
    assert_eq!(bindings[0].when, None);
    assert_eq!(bindings[1].when, Some("composer_focused".into()));

    let object_jsonc = r#"{
        // Custom keybindings
        "schema_version": 1,
        "bindings": [
            { "key": "esc", "command": "dialog.close" },
        ]
    }"#;
    let bindings2 = ThemeLoader::load_keybindings_from_str(object_jsonc).unwrap();
    assert_eq!(bindings2.len(), 1);
    assert_eq!(bindings2[0].key, "esc");
}

#[test]
fn test_user_colors_meet_contrast_requirements() {
    let resolver = ThemeResolver::new();

    // Test light theme
    let light = alloy_light();
    let resolved_light = resolver
        .resolve(&light)
        .expect("Light theme should resolve");

    for i in 1..=12 {
        let color_path = format!("color.user.{}", i);
        assert!(
            resolved_light.tokens.contains_key(&color_path),
            "Light theme should have user color {}",
            i
        );
    }

    // Ensure contrast report for light theme passes AA
    assert!(
        resolved_light.contrast_report.passes_aa,
        "Light theme user colors must pass WCAG AA. Failures: {:?}",
        resolved_light.contrast_report.failures()
    );

    // Test dark theme
    let dark = alloy_dark();
    let resolved_dark = resolver.resolve(&dark).expect("Dark theme should resolve");

    for i in 1..=12 {
        let color_path = format!("color.user.{}", i);
        assert!(
            resolved_dark.tokens.contains_key(&color_path),
            "Dark theme should have user color {}",
            i
        );
    }

    // Ensure contrast report for dark theme passes AA
    assert!(
        resolved_dark.contrast_report.passes_aa,
        "Dark theme user colors must pass WCAG AA. Failures: {:?}",
        resolved_dark.contrast_report.failures()
    );

    // Test AMOLED theme
    let amoled = alloy_amoled();
    let resolved_amoled = resolver
        .resolve(&amoled)
        .expect("AMOLED theme should resolve");

    for i in 1..=12 {
        let color_path = format!("color.user.{}", i);
        assert!(
            resolved_amoled.tokens.contains_key(&color_path),
            "AMOLED theme should have user color {} (inherited from dark)",
            i
        );
    }

    assert!(
        resolved_amoled.contrast_report.passes_aa,
        "AMOLED theme user colors must pass WCAG AA. Failures: {:?}",
        resolved_amoled.contrast_report.failures()
    );
}

#[test]
fn test_chat_background_defaults() {
    let resolver = ThemeResolver::new();
    let light = alloy_light();
    let resolved = resolver
        .resolve(&light)
        .expect("Light theme should resolve");

    // Chat background should have all required sub-tokens
    assert_eq!(
        resolved.tokens.get("chat.background").map(|s| s.as_str()),
        Some("none"),
        "Default chat background kind should be 'none'"
    );
    assert_eq!(
        resolved
            .tokens
            .get("chat.background.kind")
            .map(|s| s.as_str()),
        Some("none"),
        "Chat background.kind should default to 'none'"
    );
    assert_eq!(
        resolved
            .tokens
            .get("chat.background.value")
            .map(|s| s.as_str()),
        Some("none"),
        "Chat background.value should default to 'none'"
    );
    assert_eq!(
        resolved
            .tokens
            .get("chat.background.opacity")
            .map(|s| s.as_str()),
        Some("1"),
        "Chat background.opacity should default to '1'"
    );
}

#[test]
fn test_user_colors_in_css_vars() {
    let resolver = ThemeResolver::new();
    let light = alloy_light();
    let resolved = resolver
        .resolve(&light)
        .expect("Light theme should resolve");

    let css_vars = resolved.css_vars();

    // Check that all 12 user colors appear as CSS custom properties
    for i in 1..=12 {
        let var_name = format!("--alloy-color-user-{}", i);
        assert!(
            css_vars.contains_key(&var_name),
            "CSS vars should contain {}",
            var_name
        );
    }

    // Check chat background
    assert!(css_vars.contains_key("--alloy-chat-background"));
    assert!(css_vars.contains_key("--alloy-chat-background-kind"));
    assert!(css_vars.contains_key("--alloy-chat-background-value"));
    assert!(css_vars.contains_key("--alloy-chat-background-opacity"));
}

#[test]
fn test_contrast_fails_if_user_palette_entry_drops_below_aa() {
    let resolver = ThemeResolver::new();
    let mut theme = alloy_light();
    theme.id = "bad-palette-test".into();

    // Intentionally set user color 1 to white (#ffffff) which has 1.0:1 contrast against #ffffff canvas!
    if let Some(color) = &mut theme.tokens.color
        && let Some(user) = &mut color.user
    {
        user.c1 = Some("#ffffff".into());
    }

    let resolved = resolver
        .resolve(&theme)
        .expect("Theme should still resolve");
    assert!(
        !resolved.contrast_report.passes_aa,
        "Contrast report MUST fail AA if any palette entry drops below 4.5:1"
    );

    let failures = resolved.contrast_report.failures();
    assert!(
        failures.iter().any(|f| f.foreground_name == "color.user.1"),
        "Failures list must contain user color 1 failure"
    );
}

// ---------------------------------------------------------------------------
// Wave-2 accessibility contrast pairs (A11Y-01/09/10/11/12/13/14)
// ---------------------------------------------------------------------------

/// Resolve a builtin light theme after `mutate` has changed it, and return the failing pair names.
fn light_failures(mutate: impl FnOnce(&mut Theme)) -> Vec<String> {
    let resolver = ThemeResolver::new();
    let mut theme = alloy_light();
    theme.id = "regression".into();
    mutate(&mut theme);
    let resolved = resolver.resolve(&theme).expect("theme resolves");
    resolved
        .contrast_report
        .failures()
        .iter()
        .map(|check| check.name.clone())
        .collect()
}

#[test]
fn test_extended_contrast_pairs_are_reported() {
    let resolver = ThemeResolver::new();
    let resolved = resolver.resolve(&alloy_light()).expect("light resolves");
    let names: Vec<&str> = resolved
        .contrast_report
        .checks
        .iter()
        .map(|check| check.name.as_str())
        .collect();

    // The pairs A11Y-14 was missing. Losing one of these silently reopens the audit finding.
    let expected = [
        "muted_on_canvas",
        "muted_on_subtle",
        "muted_on_panel",
        "muted_on_elevated",
        "muted_on_hover",
        "muted_on_bubble_other",
        "error_on_canvas",
        "error_on_subtle",
        "error_on_panel",
        "error_on_elevated",
        "error_on_hover",
        "text_link_on_canvas",
        "text_link_on_subtle",
        "text_link_on_panel",
        "text_link_on_elevated",
        "text_link_on_hover",
        "text_on_accent_mention_badge",
        "selected_text_secondary_on_accent_fill",
        "text_on_accent_danger_fill",
        "bubble_own_meta_on_background",
        "avatar_initials_user_1",
        "avatar_initials_user_12",
        "text_primary_on_chrome_worst",
        "text_secondary_on_chrome_worst",
        "text_muted_on_chrome_worst",
        "text_link_on_chrome_worst",
        "text_primary_on_chat_worst",
        "text_secondary_on_chat_worst",
        "text_muted_on_chat_worst",
        "text_link_on_chat_worst",
        "source_telegram_text_on_canvas",
        "source_telegram_text_on_panel",
        "source_messenger_text_on_canvas",
        "source_messenger_text_on_panel",
        "text_primary_on_accent_subtle",
        "text_primary_on_status_draft_bg",
        "text_primary_on_status_sending_bg",
        "text_primary_on_status_failed_bg",
        "text_primary_on_status_sent_bg",
        "border_prominent_on_panel",
        "border_prominent_on_elevated",
    ];
    for name in expected {
        assert!(
            names.contains(&name),
            "contrast report is missing the '{}' pair",
            name
        );
    }
    assert!(
        resolved.contrast_report.checks.len() >= 70,
        "the extended checker should report at least 70 pairs, got {}",
        resolved.contrast_report.checks.len()
    );
}

#[test]
fn test_muted_text_regression_is_caught_on_every_surface() {
    // A muted colour that stops clearing 4.5:1 somewhere in the light palette (the audited
    // midnight-ocean value measured 3.17-3.86:1 on its own surfaces). The checker must notice on
    // every surface, not just the canvas it happened to be spot-checked on.
    let failures = light_failures(|theme| {
        if let Some(color) = &mut theme.tokens.color
            && let Some(text) = &mut color.text
        {
            text.muted = Some("#7c7c85".into());
        }
    });
    for surface in ["canvas", "subtle", "panel", "elevated", "hover"] {
        assert!(
            failures.contains(&format!("muted_on_{}", surface)),
            "muted on {} must fail for #7c7c85, got {:?}",
            surface,
            failures
        );
    }
    assert!(
        failures.contains(&"text_muted_on_chrome_worst".to_string()),
        "the worst-case chrome pair must catch muted text too, got {:?}",
        failures
    );
}

#[test]
fn test_prominent_border_regression_is_caught() {
    let failures = light_failures(|theme| {
        if let Some(color) = &mut theme.tokens.color
            && let Some(border) = &mut color.border
        {
            // Previous alloy-light prominent border (#cfcec8) measured 1.58:1 on white panel/elevated.
            border.prominent = Some("#cfcec8".into());
        }
    });
    assert!(
        failures.contains(&"border_prominent_on_panel".to_string()),
        "prominent border below 3.0:1 on panel must fail, got {:?}",
        failures
    );
    assert!(
        failures.contains(&"border_prominent_on_elevated".to_string()),
        "prominent border below 3.0:1 on elevated must fail, got {:?}",
        failures
    );
}

#[test]
fn test_error_text_regression_is_caught() {
    let failures = light_failures(|theme| {
        if let Some(color) = &mut theme.tokens.color
            && let Some(status) = &mut color.status
        {
            // The audited light error colour: 4.38:1 on the light canvas.
            status.error = Some("#dc2626".into());
        }
    });
    assert!(
        failures.contains(&"error_on_canvas".to_string()),
        "error text below 4.5:1 must fail, got {:?}",
        failures
    );
    assert!(
        failures.contains(&"error_on_hover".to_string()),
        "error text on the light hover surface must fail, got {:?}",
        failures
    );
}

#[test]
fn test_link_text_regression_is_caught_at_aa() {
    let failures = light_failures(|theme| {
        if let Some(color) = &mut theme.tokens.color
            && let Some(text) = &mut color.text
        {
            // Copper (#E8A66A) on Paper is 1.90:1 — brand guide explicitly forbids it as body/link text.
            text.link = Some("#e8a66a".into());
        }
    });
    assert!(
        failures.contains(&"text_link_on_hover".to_string()),
        "link text below 4.5:1 must fail, got {:?}",
        failures
    );
    assert!(
        failures.contains(&"text_link_on_subtle".to_string()),
        "link text on subtle must fail, got {:?}",
        failures
    );
}

#[test]
fn test_unread_badge_regression_is_caught() {
    let failures = light_failures(|theme| {
        if let Some(color) = &mut theme.tokens.color
            && let Some(status) = &mut color.status
        {
            // Dark mention fill under Ink on_accent (#17191c) drops far below 4.5:1.
            status.mention = Some("#4f46e5".into());
        }
    });
    assert!(
        failures.contains(&"text_on_accent_mention_badge".to_string()),
        "badge text below 4.5:1 must fail, got {:?}",
        failures
    );
}

#[test]
fn test_destructive_fill_label_regression_is_caught() {
    let failures = light_failures(|theme| {
        if let Some(color) = &mut theme.tokens.color
            && let Some(status) = &mut color.status
        {
            // Too light to carry on-accent text even after the 70% darkening.
            status.error = Some("#fca5a5".into());
        }
    });
    assert!(
        failures.contains(&"text_on_accent_danger_fill".to_string()),
        "danger button label below 4.5:1 must fail, got {:?}",
        failures
    );
}

#[test]
fn test_selected_text_secondary_regression_is_caught() {
    let failures = light_failures(|theme| {
        if let Some(color) = &mut theme.tokens.color {
            if let Some(accent) = &mut color.accent {
                // Mid-blue where pure white clears 4.5:1 (~4.87:1) but 84% secondary text drops below 4.5:1.
                accent.fill = Some("#0077b6".into());
            }
            if let Some(text) = &mut color.text {
                text.on_accent = Some("#ffffff".into());
            }
        }
    });
    assert!(
        failures.contains(&"selected_text_secondary_on_accent_fill".to_string()),
        "selected secondary text below 4.5:1 must fail, got {:?}",
        failures
    );
}

#[test]
fn test_own_bubble_meta_regression_is_caught() {
    let failures = light_failures(|theme| {
        if let Some(color) = &mut theme.tokens.color
            && let Some(bubble) = &mut color.bubble
            && let Some(own) = &mut bubble.own
        {
            // The audited midnight-ocean own bubble: the 82% meta measured 3.81:1.
            own.background = Some("#0077b6".into());
        }
    });
    assert!(
        failures.contains(&"bubble_own_meta_on_background".to_string()),
        "derived own-bubble meta below 4.5:1 must fail, got {:?}",
        failures
    );
}

#[test]
fn test_avatar_initials_pick_the_readable_colour() {
    // The audited dark-mode pastels: white initials measured 1.67-2.98:1.
    for (fill_hex, white_ratio_limit) in [("#fbbf24", 2.0), ("#4ade80", 2.0), ("#22d3ee", 2.0)] {
        let fill = Color::parse(fill_hex).unwrap();
        let white = Color::parse("#ffffff").unwrap();
        assert!(
            white.contrast_ratio(&fill) < white_ratio_limit,
            "white on {} should be the failing case",
            fill_hex
        );
        let chosen = ThemeResolver::avatar_initials_color(&fill);
        assert_eq!(
            chosen.to_hex(),
            crate::resolver::AVATAR_INK,
            "light {} must get near-black initials",
            fill_hex
        );
        assert!(
            chosen.contrast_ratio(&fill) >= 4.5,
            "chosen initials on {} must clear AA",
            fill_hex
        );
    }

    // The light palette is dark, so it keeps white initials.
    let dark_fill = Color::parse("#b45309").unwrap();
    assert_eq!(
        ThemeResolver::avatar_initials_color(&dark_fill).to_hex(),
        "#ffffff"
    );

    // The resolved dark theme reports a passing avatar pair for every palette entry.
    let resolver = ThemeResolver::new();
    let dark = resolver.resolve(&alloy_dark()).expect("dark resolves");
    for i in 1..=12 {
        let check = dark
            .contrast_report
            .checks
            .iter()
            .find(|check| check.name == format!("avatar_initials_user_{}", i))
            .unwrap_or_else(|| panic!("missing avatar pair for user {}", i));
        assert!(check.passes_aa, "avatar pair {} failed: {:?}", i, check);
    }
}

#[test]
fn test_avatar_initials_clear_aa_for_any_possible_fill() {
    // The white/near-black pair is guaranteed to leave one candidate above 4.5:1; the worst case is
    // the crossover luminance (~4.51:1).
    for step in 0..=255u32 {
        let value = step as f64 / 255.0;
        let fill = Color::new(value, value, value, 1.0);
        let chosen = ThemeResolver::avatar_initials_color(&fill);
        assert!(
            chosen.contrast_ratio(&fill) >= 4.5,
            "grey #{} only got {:.3}:1",
            step,
            chosen.contrast_ratio(&fill)
        );
    }
}

#[test]
fn test_resolve_accepts_valid_override_keys() {
    let resolver = ThemeResolver::new();
    let mut theme = alloy_dark();
    theme.id = "valid-overrides".into();
    theme.extends = Some("alloy-dark".into());
    let mut overrides = std::collections::BTreeMap::new();
    overrides.insert("color.accent.primary".into(), "#38bdf8".into());
    overrides.insert("custom.panel_gap".into(), "12px".into());
    overrides.insert("spacing.item-gap_2".into(), "8px".into());
    theme.overrides = Some(overrides);

    let resolved = resolver
        .resolve(&theme)
        .expect("valid override keys must resolve");
    assert_eq!(resolved.get("color.accent.primary"), Some("#38bdf8"));
    assert_eq!(resolved.get("custom.panel_gap"), Some("12px"));
    assert_eq!(resolved.get("spacing.item-gap_2"), Some("8px"));
}

#[test]
fn test_resolve_rejects_invalid_override_keys() {
    let resolver = ThemeResolver::new();
    let too_long = "a".repeat(crate::MAX_TOKEN_KEY_LEN + 1);
    let invalid_keys = [
        "",
        "color:red",
        "custom;token",
        "custom{token}",
        "custom}token",
        "custom token",
        "custom\ttoken",
        "custom\ntoken",
        "custom\"token",
        "custom'token",
        "custom\\token",
        "custom(token)",
        "custom\x00token",
        "Custom.Token",
        "custom.tökën",
        too_long.as_str(),
    ];

    for bad_key in invalid_keys {
        let mut theme = alloy_dark();
        theme.id = "bad-override-key".into();
        theme.extends = Some("alloy-dark".into());
        let mut overrides = std::collections::BTreeMap::new();
        overrides.insert(bad_key.to_string(), "12px".into());
        theme.overrides = Some(overrides);

        let err = resolver
            .resolve(&theme)
            .expect_err(&format!("key {bad_key:?} must be rejected"));
        assert!(
            matches!(err, crate::ThemeError::Validation(_)),
            "key {bad_key:?} should return ThemeError::Validation, got {err:?}"
        );
    }
}

#[test]
fn test_to_css_vars_never_emits_invalid_property_names_or_unsafe_values() {
    let mut tokens = std::collections::BTreeMap::new();
    tokens.insert("color.surface.canvas".into(), "#17191c".into());
    tokens.insert("custom.panel_gap".into(), "12px".into());
    // Directly injected malformed keys and unsafe values bypassing ThemeResolver::resolve
    tokens.insert("x:0;}body{display:none}/*".into(), "0".into());
    tokens.insert("bad key".into(), "1px".into());
    tokens.insert("bad\"quote".into(), "1px".into());
    tokens.insert("bad\nline".into(), "1px".into());
    tokens.insert(
        "custom.unsafe_semicolon".into(),
        "1px; } body { color: red; }".into(),
    );
    tokens.insert(
        "custom.unsafe_url".into(),
        "url(https://evil.example/a.css)".into(),
    );

    let resolved = crate::ResolvedTheme {
        id: "direct-test".into(),
        name: "Direct Test".into(),
        mode: ThemeMode::Dark,
        tokens,
        contrast_report: crate::ContrastReport::new(),
    };

    let css = resolved.to_css_vars();
    assert!(css.contains("  --alloy-color-surface-canvas: #17191c;\n"));
    assert!(css.contains("  --alloy-custom-panel-gap: 12px;\n"));

    for line in css.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == ":root {" || trimmed == "}" {
            continue;
        }
        let (prop, val) = trimmed
            .split_once(':')
            .expect("declaration line must have colon");
        assert!(
            crate::is_valid_css_var_name(prop),
            "emitted property name {prop:?} is outside ^--alloy-[a-z0-9-]+$"
        );
        let val = val.trim().trim_end_matches(';');
        assert!(
            crate::is_safe_css_value(val),
            "emitted value {val:?} is unsafe"
        );
    }
}
