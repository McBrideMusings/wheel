A plan for the fix.

## What each step needs

Three steps, one of them long. Read [the log](https://example.com/log) first, then run `cargo test`.

<card variant="filled">
<row justify="between">
<row><box size="36" background="blue"><icon name="search"/></box><box>**Find the cause**
<caption>Read the log for the first failure and name the file it starts in</caption></box></row>
<badge color="green">Low effort</badge>
</row>
<divider/>
<row justify="between">
<row><box size="36" background="purple"><icon name="wrench"/></box><box>**Fix the parser**
<caption>Two callers change with it</caption></box></row>
<badge color="amber">High effort</badge>
</row>
</card>

### In order

<grid columns="3">
<box background="blue">**1. Plan**
<caption>Name the files</caption></box>
<box background="purple">**2. Build**
<caption>Change them</caption></box>
<box background="green">**3. Check**
<caption>Run the tests</caption></box>
</grid>

| Check | Result | Notes |
| --- | --- | --- |
| Build | <badge color="green">passed</badge> | 14 seconds, nothing to do |
| Tests | <badge color="red">1 failed</badge> | `settings::width` expects 820 |

```rust
fn double(x: u32) -> u32 { x * 2 } // a line long enough to run past the edge of a narrow column, so the wrap button matters
```
