//! Markdown for descriptions: headings, lists, tables, quotes, code, links, bold and italic.
//! Raw HTML is shown as text.

use dioxus::prelude::*;

use crate::core::markdown::{blocks, inlines, Block, Inline};

fn view(nodes: Vec<Inline>) -> Element {
    rsx! {
        for (i, node) in nodes.into_iter().enumerate() {
            match node {
                Inline::Text(t) => rsx! { Fragment { key: "{i}", "{t}" } },
                Inline::Code(t) => rsx! { code { key: "{i}", "{t}" } },
                Inline::Bold(n) => rsx! { strong { key: "{i}", {view(n)} } },
                Inline::Italic(n) => rsx! { em { key: "{i}", {view(n)} } },
                Inline::Link(n, url) => rsx! {
                    a { key: "{i}", href: "{url}", title: "{url}", onclick: |evt| evt.stop_propagation(), {view(n)} }
                },
            }
        }
    }
}

#[component]
pub fn Markdown(text: String) -> Element {
    rsx! {
        div { class: "markdown",
            for (i, block) in blocks(&text).into_iter().enumerate() {
                match block {
                    Block::Heading(1, t) => rsx! { h1 { key: "{i}", {view(inlines(&t))} } },
                    Block::Heading(2, t) => rsx! { h2 { key: "{i}", {view(inlines(&t))} } },
                    Block::Heading(_, t) => rsx! { h3 { key: "{i}", {view(inlines(&t))} } },
                    Block::Para(t) => rsx! { p { key: "{i}", {view(inlines(&t))} } },
                    Block::Code(t) => rsx! { pre { key: "{i}", code { "{t}" } } },
                    Block::Quote(t) => rsx! { blockquote { key: "{i}", {view(inlines(&t))} } },
                    Block::Rule => rsx! { hr { key: "{i}" } },
                    Block::List(items) => rsx! {
                        ul { key: "{i}",
                            for (j, (depth, marker, t)) in items.into_iter().enumerate() {
                                li {
                                    key: "{j}",
                                    class: if marker.is_empty() { "" } else { "numbered" },
                                    style: "margin-left: {depth * 18}px;",
                                    if !marker.is_empty() {
                                        span { class: "marker", "{marker}" }
                                    }
                                    span { {view(inlines(&t))} }
                                }
                            }
                        }
                    },
                    Block::Table(rows) => rsx! {
                        table { key: "{i}",
                            for (r, row) in rows.into_iter().enumerate() {
                                tr { key: "{r}",
                                    for (c, cell) in row.into_iter().enumerate() {
                                        if r == 0 {
                                            th { key: "{c}", {view(inlines(&cell))} }
                                        } else {
                                            td { key: "{c}", {view(inlines(&cell))} }
                                        }
                                    }
                                }
                            }
                        }
                    },
                }
            }
        }
    }
}
