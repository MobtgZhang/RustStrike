use std::{borrow::Cow, collections::HashMap, sync::LazyLock};

use ab_glyph::{Font, FontRef, ScaleFont, point};

const BODY_SIZE: f32 = 18.0;
const DISPLAY_SIZE: f32 = 43.0;
const INTER: &[u8] = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");

struct Glyph {
    advance: f32,
    spans: Vec<Span>,
}

struct Span {
    bounds: [f32; 4],
    alpha: f32,
}

static BODY: LazyLock<HashMap<char, Glyph>> = LazyLock::new(|| rasterize(BODY_SIZE));
static DISPLAY: LazyLock<HashMap<char, Glyph>> = LazyLock::new(|| rasterize(DISPLAY_SIZE));

fn rasterize(size: f32) -> HashMap<char, Glyph> {
    let font = FontRef::try_from_slice(INTER).expect("bundled Inter font must be valid");
    let scaled = font.as_scaled(size);
    (' '..='~')
        .chain(['×', '…'])
        .map(|character| {
            let id = scaled.glyph_id(character);
            let mut spans: Vec<Span> = Vec::new();
            if let Some(shape) =
                scaled.outline_glyph(id.with_scale_and_position(size, point(0.0, 0.0)))
            {
                let bounds = shape.px_bounds();
                shape.draw(|column, row, coverage| {
                    let alpha = (coverage * 8.0).round() / 8.0;
                    if alpha == 0.0 {
                        return;
                    }
                    let left = bounds.min.x + column as f32;
                    let top = bounds.min.y + row as f32;
                    if let Some(span) = spans.last_mut()
                        && span.alpha == alpha
                        && span.bounds[1] == top
                        && span.bounds[0] + span.bounds[2] == left
                    {
                        span.bounds[2] += 1.0;
                    } else {
                        spans.push(Span {
                            bounds: [left, top, 1.0, 1.0],
                            alpha,
                        });
                    }
                });
            }
            (
                character,
                Glyph {
                    advance: scaled.h_advance(id),
                    spans,
                },
            )
        })
        .collect()
}

fn glyph(glyphs: &HashMap<char, Glyph>, character: char) -> &Glyph {
    glyphs.get(&character).unwrap_or_else(|| &glyphs[&'?'])
}

pub fn width(text: &str, size: f32) -> f32 {
    text.chars()
        .map(|character| glyph(&BODY, character).advance)
        .sum::<f32>()
        * size
        / BODY_SIZE
}

pub fn fit(text: &str, size: f32, available: f32) -> Cow<'_, str> {
    if width(text, size) <= available {
        return Cow::Borrowed(text);
    }
    let mut remaining = (available - width("…", size)) * BODY_SIZE / size;
    for (offset, character) in text.char_indices().rev() {
        remaining -= glyph(&BODY, character).advance;
        if remaining < 0.0 {
            let suffix = &text[offset + character.len_utf8()..];
            return format!("…{suffix}").into();
        }
    }
    Cow::Borrowed(text)
}

pub fn draw(
    text: &str,
    mut left: f32,
    baseline: f32,
    size: f32,
    mut span: impl FnMut([f32; 4], f32),
) {
    let (glyphs, raster_size) = if size > 24.0 {
        (&DISPLAY, DISPLAY_SIZE)
    } else {
        (&BODY, BODY_SIZE)
    };
    let scale = size / raster_size;
    for character in text.chars() {
        let glyph = glyph(glyphs, character);
        for part in &glyph.spans {
            let [x_offset, y_offset, width, height] = part.bounds;
            span(
                [
                    left + x_offset * scale,
                    baseline + y_offset * scale,
                    width * scale,
                    height * scale,
                ],
                part.alpha,
            );
        }
        left += glyph.advance * scale;
    }
}
