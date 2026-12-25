use crate::schema::*;
use std::collections::BTreeMap;

pub fn alloy_light() -> Theme {
    Theme {
        schema_url: Some("https://alloy.chat/schemas/v1/theme.json".into()),
        schema_version: SchemaVersion::Number(1),
        id: "alloy-light".into(),
        name: "Alloy Light".into(),
        author: "Alloy Team".into(),
        version: "0.1.0".into(),
        mode: ThemeMode::Light,
        extends: None,
        tokens: Tokens {
            color: Some(ColorTokens {
                surface: Some(SurfaceColors {
                    // Copper Fluent (Preview D): cool grey-white canvas, pure white borderless
                    // 20px cards, subtle wells and cool hover/active fills.
                    canvas: Some("#eceef2".into()),
                    subtle: Some("#f2f4f7".into()),
                    panel: Some("#ffffff".into()),
                    elevated: Some("#ffffff".into()),
                    hover: Some("#e3e7ee".into()),
                    active: Some("#dfe4ec".into()),
                }),
                background: Some("#eceef2".into()),
                text: Some(TextColors {
                    primary: Some("#17191c".into()),
                    secondary: Some("#565c66".into()),
                    muted: Some("#565c66".into()),
                    // Copper is never ordinary text on light surfaces; links and accent text use
                    // the deep copper tone, which clears 4.5:1 on every light surface.
                    link: Some("#8a501d".into()),
                    // Ink on Copper (8.47:1). Never white on Copper (2.08:1).
                    on_accent: Some("#17191c".into()),
                }),
                accent: Some(AccentColors {
                    // primary = accent text, icons and the focus ring (deep copper); fill = the
                    // Copper itself, for selected rows, rail indicator and own bubbles.
                    primary: Some("#8a501d".into()),
                    secondary: Some("#e8a66a".into()),
                    subtle: Some("#f6dec6".into()),
                    hover: Some("#dd9a5e".into()),
                    fill: Some("#e8a66a".into()),
                }),
                status: Some(StatusColors {
                    online: Some("#1d6847".into()),
                    away: Some("#8f4212".into()),
                    busy: Some("#b42318".into()),
                    offline: Some("#565c66".into()),
                    error: Some("#b42318".into()),
                    warning: Some("#8f4212".into()),
                    info: Some("#1d599c".into()),
                    success: Some("#1d6847".into()),
                    // The unread badge: Copper with Ink text.
                    mention: Some("#e8a66a".into()),
                    // Message state tints, all clearing 4.5:1 with Ink and muted copy.
                    draft_bg: Some("#f7efe5".into()),
                    sending_bg: Some("#f9ede0".into()),
                    failed_bg: Some("#fdecec".into()),
                    sent_bg: Some("#e9f2ed".into()),
                }),
                bubble: Some(BubbleColors {
                    // Own messages: solid Copper with Ink text; received: subtle neutral on white card.
                    own: Some(BubbleEndpointColors {
                        background: Some("#e8a66a".into()),
                        text: Some("#17191c".into()),
                    }),
                    other: Some(BubbleEndpointColors {
                        background: Some("#f2f4f7".into()),
                        text: Some("#17191c".into()),
                    }),
                }),
                user: Some(UserColors {
                    c1: Some("#b91c1c".into()),
                    c2: Some("#a83c0c".into()),
                    c3: Some("#94520a".into()),
                    c4: Some("#13703a".into()),
                    c5: Some("#0d6b64".into()),
                    c6: Some("#0369a1".into()),
                    c7: Some("#1d4ed8".into()),
                    c8: Some("#4338ca".into()),
                    c9: Some("#6d28d9".into()),
                    c10: Some("#a21caf".into()),
                    c11: Some("#be123c".into()),
                    c12: Some("#0c6a84".into()),
                }),
                border: Some(BorderColors {
                    subtle: Some("#dde0e6".into()),
                    prominent: Some("#868c96".into()),
                    floating: Some("#d6dae2".into()),
                    hairline: Some("#e4e7ec".into()),
                }),
                source: Some(SourceColors {
                    // Source dots use the exact brand hues; text variants are darkened to clear 4.5:1.
                    telegram: Some("#269bd0".into()),
                    telegram_text: Some("#17678f".into()),
                    messenger: Some("#0866FF".into()),
                    messenger_text: Some("#005ce6".into()),
                }),
                scrim: Some("#17191c99".into()),
            }),
            typography: Some(TypographyTokens {
                font_family: Some(FontFamilyTokens {
                    sans: Some(
                        "'Inter Variable', Inter, system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif"
                            .into(),
                    ),
                    mono: Some("'JetBrains Mono Variable', 'JetBrains Mono', ui-monospace, monospace".into()),
                    display: Some("'Inter Variable', Inter, system-ui, sans-serif".into()),
                }),
                size: Some(FontSizeTokens {
                    xs: Some("12px".into()),
                    sm: Some("14px".into()),
                    base: Some("15px".into()),
                    lg: Some("16px".into()),
                    xl: Some("20px".into()),
                    xxl: Some("28px".into()),
                }),
                weight: Some(FontWeightTokens {
                    regular: Some("400".into()),
                    medium: Some("500".into()),
                    semibold: Some("600".into()),
                    bold: Some("700".into()),
                }),
                line_height: Some(LineHeightTokens {
                    tight: Some("1.15".into()),
                    normal: Some("1.5".into()),
                    relaxed: Some("1.75".into()),
                }),
            }),
            spacing: Some(SpacingTokens {
                density: Some(DensityPreset::Normal),
                presets: Some(SpacingPresets {
                    compact: Some(DensityPresetTokens {
                        message_padding: Some("4px".into()),
                        avatar_size: Some("28px".into()),
                        item_gap: Some("4px".into()),
                    }),
                    normal: Some(DensityPresetTokens {
                        message_padding: Some("8px".into()),
                        avatar_size: Some("36px".into()),
                        item_gap: Some("8px".into()),
                    }),
                    cozy: Some(DensityPresetTokens {
                        message_padding: Some("12px".into()),
                        avatar_size: Some("40px".into()),
                        item_gap: Some("12px".into()),
                    }),
                }),
                scale: Some({
                    let mut m = BTreeMap::new();
                    m.insert("1".into(), "4px".into());
                    m.insert("2".into(), "8px".into());
                    m.insert("3".into(), "12px".into());
                    m.insert("4".into(), "16px".into());
                    m.insert("5".into(), "20px".into());
                    m.insert("6".into(), "24px".into());
                    m.insert("7".into(), "32px".into());
                    m.insert("8".into(), "40px".into());
                    m
                }),
                message_padding: Some("8px".into()),
                avatar_size: Some("36px".into()),
            }),
            radii: Some(RadiiTokens {
                none: Some("0px".into()),
                // Copper Fluent 4-step scale: small 6, control 12, card 20, pill 9999.
                sm: Some("6px".into()),
                md: Some("12px".into()),
                lg: Some("12px".into()),
                xl: Some("20px".into()),
                xxl: Some("20px".into()),
                full: Some("9999px".into()),
            }),
            elevation: Some(ElevationTokens {
                // Flat surfaces: shadows only lift what floats (menus, dialogs, popovers).
                none: Some("none".into()),
                sm: Some("0 1px 2px 0 rgba(23, 25, 28, 0.06)".into()),
                md: Some("0 6px 16px -4px rgba(23, 25, 28, 0.12)".into()),
                lg: Some("0 16px 40px -12px rgba(23, 25, 28, 0.2)".into()),
            }),
            motion: Some(MotionTokens {
                duration: Some(MotionDurationTokens {
                    fast: Some("120ms".into()),
                    normal: Some("180ms".into()),
                    slow: Some("240ms".into()),
                }),
                easing: Some(MotionEasingTokens {
                    ease: Some("ease".into()),
                    ease_in_out: Some("cubic-bezier(0.4, 0, 0.2, 1)".into()),
                }),
                reduced_motion: Some(false),
            }),
            layout: Some(LayoutTokens {
                message_style: Some(MessageStyle::Bubble),
                avatar_shape: Some(AvatarShape::Circle),
            }),
            chat: Some(ChatTokens {
                background: Some(ChatBackgroundTokens {
                    kind: Some("none".into()),
                    value: Some("none".into()),
                    opacity: Some("1".into()),
                }),
            }),
            icon: Some(IconTokens {
                stroke_width: Some("1.75".into()),
            }),
        },
        overrides: None,
    }
}

pub fn alloy_dark() -> Theme {
    Theme {
        schema_url: Some("https://alloy.chat/schemas/v1/theme.json".into()),
        schema_version: SchemaVersion::Number(1),
        id: "alloy-dark".into(),
        name: "Alloy Dark".into(),
        author: "Alloy Team".into(),
        version: "0.1.0".into(),
        mode: ThemeMode::Dark,
        extends: None,
        tokens: Tokens {
            color: Some(ColorTokens {
                surface: Some(SurfaceColors {
                    // Copper Fluent Dark (Preview D): deep canvas (#111316), 20px cards (#1C1F24),
                    // subtle fields/bubbles (#252931), hover (#2C313B), nav active (#252A33).
                    canvas: Some("#111316".into()),
                    subtle: Some("#252931".into()),
                    panel: Some("#1c1f24".into()),
                    elevated: Some("#242830".into()),
                    hover: Some("#2c313b".into()),
                    active: Some("#252a33".into()),
                }),
                background: Some("#111316".into()),
                text: Some(TextColors {
                    primary: Some("#f3f4f6".into()),
                    secondary: Some("#a1a9b5".into()),
                    muted: Some("#a1a9b5".into()),
                    link: Some("#e8a66a".into()),
                    // Ink on Copper (8.47:1). Never white on Copper (2.08:1).
                    on_accent: Some("#17191c".into()),
                }),
                accent: Some(AccentColors {
                    primary: Some("#e8a66a".into()),
                    secondary: Some("#f0be91".into()),
                    subtle: Some("#3d2e20".into()),
                    hover: Some("#f0b985".into()),
                    fill: Some("#e8a66a".into()),
                }),
                status: Some(StatusColors {
                    online: Some("#6fd4a4".into()),
                    away: Some("#f0b27a".into()),
                    busy: Some("#f9857d".into()),
                    offline: Some("#a1a9b5".into()),
                    error: Some("#f9857d".into()),
                    warning: Some("#f0b27a".into()),
                    info: Some("#7cb8f7".into()),
                    success: Some("#6fd4a4".into()),
                    mention: Some("#e8a66a".into()),
                    draft_bg: Some("#2b2520".into()),
                    sending_bg: Some("#362b21".into()),
                    failed_bg: Some("#3b2023".into()),
                    sent_bg: Some("#1b3328".into()),
                }),
                bubble: Some(BubbleColors {
                    // Own messages: solid Copper with Ink text; received: subtle dark (#252931)
                    // visibly distinct from the #1C1F24 card surface.
                    own: Some(BubbleEndpointColors {
                        background: Some("#e8a66a".into()),
                        text: Some("#17191c".into()),
                    }),
                    other: Some(BubbleEndpointColors {
                        background: Some("#252931".into()),
                        text: Some("#f3f4f6".into()),
                    }),
                }),
                user: Some(UserColors {
                    c1: Some("#f87171".into()),
                    c2: Some("#fb923c".into()),
                    c3: Some("#fbbf24".into()),
                    c4: Some("#4ade80".into()),
                    c5: Some("#2dd4bf".into()),
                    c6: Some("#38bdf8".into()),
                    c7: Some("#60a5fa".into()),
                    c8: Some("#818cf8".into()),
                    c9: Some("#a78bfa".into()),
                    c10: Some("#e879f9".into()),
                    c11: Some("#fb7185".into()),
                    c12: Some("#22d3ee".into()),
                }),
                border: Some(BorderColors {
                    subtle: Some("#2f343d".into()),
                    prominent: Some("#787f8a".into()),
                    floating: Some("#363b45".into()),
                    hairline: Some("#2f343d".into()),
                }),
                source: Some(SourceColors {
                    telegram: Some("#269bd0".into()),
                    telegram_text: Some("#5cbce8".into()),
                    messenger: Some("#0866FF".into()),
                    messenger_text: Some("#3c87ff".into()),
                }),
                scrim: Some("#000000b3".into()),
            }),
            typography: Some(TypographyTokens {
                font_family: Some(FontFamilyTokens {
                    sans: Some(
                        "'Inter Variable', Inter, system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif"
                            .into(),
                    ),
                    mono: Some("'JetBrains Mono Variable', 'JetBrains Mono', ui-monospace, monospace".into()),
                    display: Some("'Inter Variable', Inter, system-ui, sans-serif".into()),
                }),
                size: Some(FontSizeTokens {
                    xs: Some("12px".into()),
                    sm: Some("14px".into()),
                    base: Some("15px".into()),
                    lg: Some("16px".into()),
                    xl: Some("20px".into()),
                    xxl: Some("28px".into()),
                }),
                weight: Some(FontWeightTokens {
                    regular: Some("400".into()),
                    medium: Some("500".into()),
                    semibold: Some("600".into()),
                    bold: Some("700".into()),
                }),
                line_height: Some(LineHeightTokens {
                    tight: Some("1.15".into()),
                    normal: Some("1.5".into()),
                    relaxed: Some("1.75".into()),
                }),
            }),
            spacing: Some(SpacingTokens {
                density: Some(DensityPreset::Normal),
                presets: Some(SpacingPresets {
                    compact: Some(DensityPresetTokens {
                        message_padding: Some("4px".into()),
                        avatar_size: Some("28px".into()),
                        item_gap: Some("4px".into()),
                    }),
                    normal: Some(DensityPresetTokens {
                        message_padding: Some("8px".into()),
                        avatar_size: Some("36px".into()),
                        item_gap: Some("8px".into()),
                    }),
                    cozy: Some(DensityPresetTokens {
                        message_padding: Some("12px".into()),
                        avatar_size: Some("40px".into()),
                        item_gap: Some("12px".into()),
                    }),
                }),
                scale: Some({
                    let mut m = BTreeMap::new();
                    m.insert("1".into(), "4px".into());
                    m.insert("2".into(), "8px".into());
                    m.insert("3".into(), "12px".into());
                    m.insert("4".into(), "16px".into());
                    m.insert("5".into(), "20px".into());
                    m.insert("6".into(), "24px".into());
                    m.insert("7".into(), "32px".into());
                    m.insert("8".into(), "40px".into());
                    m
                }),
                message_padding: Some("8px".into()),
                avatar_size: Some("36px".into()),
            }),
            radii: Some(RadiiTokens {
                none: Some("0px".into()),
                // Copper Fluent 4-step scale: small 6, control 12, card 20, pill 9999.
                sm: Some("6px".into()),
                md: Some("12px".into()),
                lg: Some("12px".into()),
                xl: Some("20px".into()),
                xxl: Some("20px".into()),
                full: Some("9999px".into()),
            }),
            elevation: Some(ElevationTokens {
                // Flat surfaces: shadows only lift what floats (menus, dialogs, popovers).
                none: Some("none".into()),
                sm: Some("0 1px 2px 0 rgba(0, 0, 0, 0.32)".into()),
                md: Some("0 6px 16px -4px rgba(0, 0, 0, 0.48)".into()),
                lg: Some("0 16px 40px -12px rgba(0, 0, 0, 0.6)".into()),
            }),
            motion: Some(MotionTokens {
                duration: Some(MotionDurationTokens {
                    fast: Some("120ms".into()),
                    normal: Some("180ms".into()),
                    slow: Some("240ms".into()),
                }),
                easing: Some(MotionEasingTokens {
                    ease: Some("ease".into()),
                    ease_in_out: Some("cubic-bezier(0.4, 0, 0.2, 1)".into()),
                }),
                reduced_motion: Some(false),
            }),
            layout: Some(LayoutTokens {
                message_style: Some(MessageStyle::Bubble),
                avatar_shape: Some(AvatarShape::Circle),
            }),
            chat: Some(ChatTokens {
                background: Some(ChatBackgroundTokens {
                    kind: Some("none".into()),
                    value: Some("none".into()),
                    opacity: Some("1".into()),
                }),
            }),
            icon: Some(IconTokens {
                stroke_width: Some("1.75".into()),
            }),
        },
        overrides: None,
    }
}

pub fn alloy_amoled() -> Theme {
    let mut theme = alloy_dark();
    theme.id = "alloy-amoled".into();
    theme.name = "Alloy AMOLED".into();
    theme.mode = ThemeMode::Amoled;
    // The dark brand mapping on true black (ADR 0023).
    if let Some(color) = &mut theme.tokens.color {
        color.background = Some("#000000".into());
        if let Some(source) = &mut color.source {
            source.messenger_text = Some("#1770ff".into());
        }
        if let Some(surface) = &mut color.surface {
            surface.canvas = Some("#000000".into());
            surface.subtle = Some("#0e0f11".into());
            surface.panel = Some("#0a0b0c".into());
            surface.elevated = Some("#16171a".into());
            surface.hover = Some("#1c1e21".into());
            surface.active = Some("#24262a".into());
        }
        if let Some(border) = &mut color.border {
            border.subtle = Some("#1f2124".into());
            border.prominent = Some("#646669".into());
            border.hairline = Some("#1f2124".into());
        }
        if let Some(bubble) = &mut color.bubble {
            if let Some(own) = &mut bubble.own {
                own.background = Some("#443223".into());
                own.text = Some("#f5f5f2".into());
            }
            if let Some(other) = &mut bubble.other {
                other.background = Some("#16171a".into());
                other.text = Some("#f5f5f2".into());
            }
        }
    }
    theme
}
