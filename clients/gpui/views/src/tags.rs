//! A reply's layout tags (`wheel_chat::tags`) as the Mac draws them: cards, rows, grids, icon tiles
//! and chips, their Markdown drawn by the same `blocks_el` as the reply around them.
use crate::chat::{Highlights, Texts, blocks_el};
use gpui::{App, FontWeight, IntoElement as _, ParentElement as _, Styled as _, div, prelude::FluentBuilder as _, px, relative, rems, rgb};
use wheel_chat::tags::{TagAlign, TagColor, TextRole, tag_shades};
use wheel_chat::METRICS;
use wheel_gpui_core::{design, markdown::{TagBlock, Text}};
use wheel_plugin_view::symbols::symbol;

const LINE_HEIGHT: f32 = 1.5;
/// A caption's size against the body's.
const CAPTION: f32 = 0.93;

/// `nodes` in a column `gap` points apart.
pub fn column(nodes: &[TagBlock], gap: f32, align: TagAlign, texts: &mut Texts, highlights: &Highlights, cx: &mut App) -> gpui::Div {
    let mut col = div().flex().flex_col().gap(px(gap)).line_height(relative(LINE_HEIGHT));
    for node in nodes {
        col = col.child(node_el(node, align, texts, highlights, cx));
    }
    col
}

/// A chip: its words on the colour's wash.
pub fn badge_el(label: &Text, color: TagColor, texts: &mut Texts) -> gpui::Div {
    let shades = tag_shades(color, true);
    div()
        .flex_none()
        .h(px(20.))
        .px(px(8.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(rgb(shades.wash))
        .text_size(rems(12. / 16.))
        .line_height(relative(1.))
        .font_weight(FontWeight(550.))
        .whitespace_nowrap()
        .text_color(rgb(shades.text))
        .child(texts.inline("badge", label, shades.text))
}

fn node_el(node: &TagBlock, align: TagAlign, texts: &mut Texts, highlights: &Highlights, cx: &mut App) -> gpui::Div {
    match node {
        TagBlock::Box { style, nodes } => {
            let shades = style.fill.map(|f| tag_shades(f, true));
            let frame = |d: gpui::Div| d.rounded(px(style.radius as f32)).when(style.border, |d| d.border_1().border_color(rgb(design::DARK.line)));
            if let Some(side) = style.side {
                let mut tile = frame(div().flex_none().size(px(side as f32)).flex().items_center().justify_center());
                if let Some(s) = shades {
                    tile = tile.bg(rgb(s.tile));
                }
                for n in nodes {
                    tile = tile.child(match n {
                        TagBlock::Icon { name, size, .. } => icon_el(name, *size as f32, shades.map_or(design::DARK.text, |s| s.on_tile), texts),
                        other => node_el(other, TagAlign::Center, texts, highlights, cx),
                    });
                }
                return tile;
            }
            frame(column(nodes, style.gap as f32, style.align, texts, highlights, cx))
                .min_w_0()
                .px(px(style.pad_x as f32))
                .py(px(style.pad_y as f32))
                .when_some(shades, |d, s| d.bg(rgb(s.wash)))
                .when(style.align == TagAlign::Center, |d| d.text_center())
                .when(style.align == TagAlign::End, |d| d.text_right())
        }
        TagBlock::Row { gap, align: across, justify, nodes } => {
            let mut row = div().flex().w_full().min_w_0().gap(px(*gap as f32));
            row = match across {
                TagAlign::Center => row.items_center(),
                TagAlign::End => row.items_end(),
                _ => row.items_start(),
            };
            row = match justify {
                TagAlign::Center => row.justify_center(),
                TagAlign::End => row.justify_end(),
                TagAlign::Between => row.justify_between(),
                TagAlign::Start => row,
            };
            for n in nodes {
                let el = node_el(n, align, texts, highlights, cx);
                row = row.child(match n {
                    TagBlock::Box { style, .. } if style.grow => el.flex_1().min_w_0(),
                    TagBlock::Box { style, .. } if style.side.is_none() => el.flex_initial(),
                    TagBlock::Text { .. } => el.flex_initial().min_w_0(),
                    _ => el,
                });
            }
            row
        }
        TagBlock::Grid { columns, gap, nodes } => {
            // Cells of one row are as tall as its tallest.
            let mut grid = div().flex().flex_col().gap(px(*gap as f32));
            for cells in nodes.chunks(*columns as usize) {
                let mut row = div().flex().items_stretch().gap(px(*gap as f32));
                for k in 0..*columns as usize {
                    let cell = div().flex_1().min_w_0().flex().flex_col();
                    row = row.child(match cells.get(k) {
                        Some(n) => {
                            // A cell that only holds a box is that box, filling it.
                            let inner = match n {
                                TagBlock::Box { style, nodes } if !style.border && style.fill.is_none() && nodes.len() == 1 => &nodes[0],
                                n => n,
                            };
                            cell.child(node_el(inner, align, texts, highlights, cx).flex_1())
                        }
                        None => cell,
                    });
                }
                grid = grid.child(row);
            }
            grid
        }
        TagBlock::Divider => div().flex_none().h(px(1.)).w_full().bg(rgb(design::DARK.line_subtle)),
        TagBlock::Icon { name, color, size } => {
            let shade = color.filter(|c| *c != TagColor::Surface).map_or(design::DARK.text_2, |c| tag_shades(c, true).text);
            div().flex().when(align == TagAlign::Center, |d| d.justify_center()).child(icon_el(name, *size as f32, shade, texts))
        }
        TagBlock::Badge { label, color } => div().flex().when(align == TagAlign::Center, |d| d.justify_center()).child(badge_el(label, *color, texts)),
        TagBlock::Text { blocks, style } => {
            let (body, tint) = (texts.body, texts.look.bold_tint);
            let shade = |c: Option<TagColor>| c.filter(|c| *c != TagColor::Surface).map(|c| tag_shades(c, true).text);
            if let Some(c) = shade(style.color) {
                texts.body = c;
                texts.look.bold_tint = Some(c);
            } else if style.role == TextRole::Caption {
                texts.body = design::DARK.text_2;
            } else if style.strong {
                texts.body = texts.look.bold_colour();
            }
            if let Some(c) = shade(style.bold_color) {
                texts.look.bold_tint = Some(c);
            }
            let el = blocks_el(blocks, texts, highlights, cx)
                .line_height(relative(LINE_HEIGHT))
                .when(style.strong, |d| d.font_weight(FontWeight(texts.look.bold_weight)))
                .when(style.role == TextRole::Caption, |d| d.text_size(rems(METRICS.size as f32 / 16. * CAPTION)))
                .when(style.align == Some(TagAlign::Center), |d| d.text_center())
                .when(style.align == Some(TagAlign::End), |d| d.text_right());
            (texts.body, texts.look.bold_tint) = (body, tint);
            el
        }
    }
}

fn icon_el(name: &str, size: f32, color: u32, texts: &Texts) -> gpui::Div {
    div().flex_none().children(symbol(texts.symbols, texts.raster, name, size, color).map(|i| i.into_any_element()))
}
