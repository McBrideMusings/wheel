//! The reply both apps draw under the chat's type settings: one of every element a chat can draw.

/// The sample's picture, by the name each app answers it under.
pub const PICTURE: &str = "sample-picture.svg";

#[uniffi::export]
pub fn chat_sample() -> String {
    format!(r#"## A sample reply

The build **failed on one test**. Run `cargo test settings` again, or read [the log](https://example.com/log).

- A bullet with a second line long enough to wrap, so the hanging indent and the line height both show.
- A second bullet.

1. First step.
2. Second step.

- [x] A task that is done
- [ ] A task still open

| Check | Result | Time |
| --- | --- | --- |
| Build | <badge color="green">passed</badge> | 14 s |
| Tests | <badge color="red">1 failed</badge> | 41 s |

<card variant="filled">
<row justify="between">
<row><box size="36" background="blue"><icon name="search"/></box><box>**Find the cause**
<caption>Read the log for the first failure</caption></box></row>
<badge color="green">Low effort</badge>
</row>
<divider/>
<row justify="between">
<row><box size="36" background="purple"><icon name="wrench"/></box><box>**Fix the parser**
<caption>Two callers change with it</caption></box></row>
<badge color="amber">High effort</badge>
</row>
</card>

<grid columns="3">
<box background="blue">**1. Plan**
<caption>Name the files</caption></box>
<box background="purple">**2. Build**
<caption>Change them</caption></box>
<box background="green">**3. Check**
<caption>Run the tests</caption></box>
</grid>

> [!NOTE]
> Worth knowing before you read on.

> [!TIP]
> A faster way to do it.

> [!IMPORTANT]
> Something you have to do.

> [!WARNING]
> This can go wrong.

> [!CAUTION]
> This cannot be undone.

> A quoted line from someone else.

```rust
fn double(x: u32) -> u32 {{
    x * 2 // twice
}}
```

```mermaid
flowchart LR
  Edit --> Build --> Ship
```

```chart
{{"mark": "bar", "data": {{"values": [{{"x": "Mon", "y": 3}}, {{"x": "Tue", "y": 5}}, {{"x": "Wed", "y": 2}}]}}, "encoding": {{"x": {{"field": "x", "sort": null}}, "y": {{"field": "y", "type": "quantitative"}}}}}}
```

![A sample picture]({PICTURE})
"#)
}

/// The sample's picture itself, for the client that decodes SVG.
pub fn chat_sample_picture() -> String {
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="140" viewBox="0 0 320 140"><rect width="320" height="140" fill="#2b3240"/><circle cx="250" cy="42" r="18" fill="#e8c268"/><path d="M0 140 L92 62 L150 112 L204 78 L320 140 Z" fill="#6f8f72"/></svg>"##.to_owned()
}
