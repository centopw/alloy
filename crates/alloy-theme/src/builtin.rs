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
                    // Alloy brand kit v1.0 (ADR 0023): Paper canvas, white raised chrome, the
                    // subtle neutral for wells and hover. Flat and opaque; hairlines separate panes.
                    canvas: Some("#f5f5f2".into()),
                    subtle: Some("#efeeea".into()),
                    panel: Some("#ffffff".into()),
                    elevated: Some("#ffffff".into()),
                    hover: Some("#f1f0ec".into()),
                    active: Some("#e6e5e0".into()),
                }),
                background: Some("#f5f5f2".into()),
                text: Some(TextColors {
                    primary: Some("#17191c".into()),
                    secondary: Some("#4a4e53".into()),
                    muted: Some("#62676c".into()),
                    // Copper is never ordinary text on Paper (1.90:1); links and accent text use
                    // the deep copper tone, which clears 4.5:1 on every light surface.
                    link: Some("#8a501d".into()),
                    // Ink on Copper (8.47:1). Never white on Copper (2.08:1).
                    on_accent: Some("#17191c".into()),
                }),
                accent: Some(AccentColors {
                    // primary = accent text, icons and the focus ring (deep copper, 5.6:1 on
                    // Paper); fill = the Copper itself, for selected controls and primary actions.
                    primary: Some("#8a501d".into()),
                    secondary: Some("#e8a66a".into()),
                    subtle: Some("#fbeadb".into()),
                    hover: Some("#dd9a5e".into()),
                    fill: Some("#e8a66a".into()),
                }),
                status: Some(StatusColors {
                    online: Some("#2c7250".into()),
                    away: Some("#94520a".into()),
                    busy: Some("#b23a37".into()),
                    offline: Some("#666b70".into()),
                    // Brand error #C84542 is the tint base; as text it needs this deeper tone.
                    error: Some("#b23a37".into()),
                    warning: Some("#94520a".into()),
                    info: Some("#1f6e99".into()),
                    success: Some("#2c7250".into()),
                    // The unread badge: Copper with Ink text.
                    mention: Some("#e8a66a".into()),
                    // Message state tints (brand kit interface-components.png): warm neutrals,
                    // muted red and soft green, all clearing 4.5:1 with Ink and muted copy.
                    draft_bg: Some("#f7efe5".into()),
                    sending_bg: Some("#f9ede0".into()),
                    failed_bg: Some("#fce9e9".into()),
                    sent_bg: Some("#e9f2ed".into()),
                }),
                bubble: Some(BubbleColors {
                    // Own messages: a light Copper tint with Ink text; received: the subtle
                    // neutral (brand mockup, unified-inbox-desktop).
                    own: Some(BubbleEndpointColors {
                        background: Some("#f6dfcc".into()),
                        text: Some("#17191c".into()),
                    }),
                    other: Some(BubbleEndpointColors {
                        background: Some("#efeeea".into()),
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
                    // The brand hairline (#DEDDD8).
                    subtle: Some("#deddd8".into()),
                    prominent: Some("#8e8d89".into()),
                    floating: Some("#deddd8".into()),
                    hairline: Some("#deddd8".into()),
                }),
                source: Some(SourceColors {
                    // Source dots use the exact brand hues; text variants are darkened to clear 4.5:1.
                    telegram: Some("#269bd0".into()),
                    telegram_text: Some("#17678f".into()),
                    messenger: Some("#0866FF".into()),
                    messenger_text: Some("#0464ff".into()),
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
                    sm: Some("13px".into()),
                    base: Some("14px".into()),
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
                // Brand radii: small 6, control 10, card 16.
                sm: Some("6px".into()),
                md: Some("10px".into()),
                lg: Some("10px".into()),
                xl: Some("16px".into()),
                xxl: Some("16px".into()),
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
                    // Alloy brand kit v1.0 (ADR 0023): Ink (#17191C) canvas, #222427 raised chrome.
                    // Flat and opaque; hairlines separate panes.
                    canvas: Some("#17191c".into()),
                    subtle: Some("#1e2024".into()),
                    panel: Some("#222427".into()),
                    elevated: Some("#282b2f".into()),
                    hover: Some("#2d3035".into()),
                    active: Some("#34383e".into()),
                }),
                background: Some("#17191c".into()),
                text: Some(TextColors {
                    primary: Some("#f5f5f2".into()),
                    secondary: Some("#c2c4c6".into()),
                    muted: Some("#9a9ea3".into()),
                    link: Some("#e8a66a".into()),
                    // Ink on Copper (8.47:1). Never white on Copper (2.08:1).
                    on_accent: Some("#17191c".into()),
                }),
                accent: Some(AccentColors {
                    primary: Some("#e8a66a".into()),
                    secondary: Some("#f0be91".into()),
                    subtle: Some("#3a2d22".into()),
                    hover: Some("#f0b985".into()),
                    fill: Some("#e8a66a".into()),
                }),
                status: Some(StatusColors {
                    online: Some("#5fb98a".into()),
                    away: Some("#e0a64e".into()),
                    busy: Some("#ef8380".into()),
                    offline: Some("#9a9ea3".into()),
                    error: Some("#ef8380".into()),
                    warning: Some("#e0a64e".into()),
                    info: Some("#5db8e3".into()),
                    success: Some("#5fb98a".into()),
                    mention: Some("#e8a66a".into()),
                    draft_bg: Some("#2b2520".into()),
                    sending_bg: Some("#362b21".into()),
                    failed_bg: Some("#3d2224".into()),
                    sent_bg: Some("#1f3028".into()),
                }),
                bubble: Some(BubbleColors {
                    // Own messages: a warm Copper tint with Paper text; received: raised dark (#222427).
                    own: Some(BubbleEndpointColors {
                        background: Some("#443223".into()),
                        text: Some("#f5f5f2".into()),
                    }),
                    other: Some(BubbleEndpointColors {
                        background: Some("#222427".into()),
                        text: Some("#f5f5f2".into()),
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
                    subtle: Some("#2e3034".into()),
                    prominent: Some("#747679".into()),
                    floating: Some("#36393e".into()),
                    hairline: Some("#2e3034".into()),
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
                    sm: Some("13px".into()),
                    base: Some("14px".into()),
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
                // Brand radii: small 6, control 10, card 16.
                sm: Some("6px".into()),
                md: Some("10px".into()),
                lg: Some("10px".into()),
                xl: Some("16px".into()),
                xxl: Some("16px".into()),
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
        if let Some(bubble) = &mut color.bubble
            && let Some(other) = &mut bubble.other
        {
            other.background = Some("#16171a".into());
        }
    }
    theme
}
