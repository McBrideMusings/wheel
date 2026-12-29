-- The component gallery pane: one page with a table per class of control. It draws the basic components with every
-- option, the SwiftUI controls, the Table, the modifiers, then Wheel's own components. Nothing on it is wired to a
-- backend; every control raises `{ type = "act" }`, which `update` ignores, except the Video row's bar, the Bound state class's Add and Reverse,
-- the Modifiers class's gesture, focused, onKeyPress, onHover and onGeometryChange rows and the drawn Canvas, which set ui.state values. Those bindings
-- mount the page: `view` runs once, and each change writes only the properties that read it.
--
-- Every change to how the client draws a component, a property or a modifier updates this file in the same change.

local function copy(props)
    local p = {}
    if props then
        for k, v in props do p[k] = v end
    end
    return p
end

-- A node of `component` with `children` as its array part and `props` as its properties.
local function put(component, children, props)
    local n = copy(props)
    if children then
        for i, c in ipairs(children) do n[i] = c end
    end
    return ui[component](n)
end

local function col(children, props) return put("Column", children, props) end
local function row(children, props) return put("Row", children, props) end

-- The font modifiers this page gives its headings and captions; a Text has no style of its own.
local STYLE = {
    h1 = { { font = { size = 28, weight = "bold" } } },
    h2 = { { font = { size = 20, weight = "bold" } } },
    h3 = { { font = { size = 17, weight = "semibold" } } },
    h4 = { { font = { size = 15, weight = "bold" } } },
    h5 = { { font = { size = 14, weight = "semibold" } } },
    caption = { { font = { size = 12 } }, { foregroundStyle = "secondary" } },
}

local function txt(t, style, props)
    local p = copy(props)
    p.text = t
    if style then
        local mods = table.clone(STYLE[style])
        for _, m in p.modifiers or {} do table.insert(mods, m) end
        p.modifiers = mods
    end
    return put("Text", nil, p)
end

local function secondary(t, style, props)
    local p = copy(props)
    local mods = { { foregroundStyle = "secondary" } }
    for _, m in p.modifiers or {} do table.insert(mods, m) end
    p.modifiers = mods
    return txt(t, style, p)
end

-- A TextField's modifiers drawing it as a filled, bordered box.
local FIELD_BOX = {
    { textFieldStyle = "plain" }, { padding = { vertical = 8, horizontal = 10 } }, { background = "controlBackground" },
    { clipShape = { cornerRadius = 8 } }, { overlay = { stroke = "separator", cornerRadius = 8 } },
}

local function act() return { type = "act" } end

local function button(child, variant)
    local p = { child = child, action = act() }
    if variant then p.variant = variant end
    return put("Button", nil, p)
end

local function concat(into, more)
    for _, v in ipairs(more) do table.insert(into, v) end
    return into
end

-- ---- table layout: fixed-width cells so the columns line up, where the pane is wide enough for them; a narrower pane
-- (a phone) gets each row stacked: its names, its option, then its example, so nothing runs off the pane's edge.
local W = { 130, 130, 230 }

local function fits(wide, narrow)
    return put("ViewThatFits", { wide, narrow }, { ["in"] = "horizontal" })
end

local function stacked(children)
    return col({ col(children, { align = "start", modifiers = { { padding = { vertical = 8 } }, { frame = { maxWidth = "infinity", alignment = "leading" } } } }), put("Divider") })
end

local function cell(content, i)
    local mods
    if i < #W then
        mods = { { frame = { width = W[i + 1], alignment = "leading" } } }
    else
        mods = { { frame = { maxWidth = "infinity", alignment = "leading" } } }
    end
    table.insert(mods, { padding = { vertical = 8, trailing = 12 } })
    return col({ content }, { align = "start", modifiers = mods })
end

local function header()
    local cells = {}
    for i, t in ipairs({ "Component", "SwiftUI", "Option", "Example" }) do
        table.insert(cells, cell(secondary(t, "caption", { modifiers = { { fontWeight = "semibold" } } }), i - 1))
    end
    return fits(col({ row(cells, { justify = "start", align = "start" }), put("Divider") }), col({}))
end

-- One table row per option; the component's name and SwiftUI class on its first row only.
local function comp_rows(name, swiftui, options)
    local rows = {}
    for k, o in ipairs(options) do
        local opt, ex = o[1], o[2]
        local cells = {
            cell(txt(if k == 1 then name else "", nil, { modifiers = { { fontWeight = "semibold" } } }), 0),
            cell(secondary(if k == 1 then swiftui else ""), 1),
            cell(secondary(opt, "caption"), 2),
            cell(ex, 3),
        }
        local narrow = {}
        if k == 1 then
            table.insert(narrow, row({ txt(name, nil, { modifiers = { { fontWeight = "semibold" } } }), secondary(swiftui) }, { justify = "start", align = "start" }))
        end
        table.insert(narrow, secondary(opt, "caption"))
        table.insert(narrow, ex)
        table.insert(rows, fits(col({ row(cells, { justify = "start", align = "start" }), put("Divider") }), stacked(narrow)))
    end
    return rows
end

-- One Card around a class: its heading, its blurb and its table.
local function boxed(title, blurb, body)
    local children = { txt(title, "h2"), secondary(blurb, nil, { modifiers = { { padding = { bottom = 8 } } } }) }
    concat(children, body)
    local inner = col(children, {
        align = "start",
        modifiers = { { padding = 20 }, { frame = { maxWidth = "infinity", alignment = "leading" } } },
    })
    return col({ put("Card", nil, { child = inner }) }, { modifiers = { { padding = { top = 24 } } } })
end

local function klass(title, blurb, comps)
    local rows = { header() }
    for _, c in ipairs(comps) do
        concat(rows, comp_rows(c[1], c[2], c[3]))
    end
    return boxed(title, blurb, rows)
end

local function opts()
    return { { label = "All", value = "a" }, { label = "Open", value = "b" }, { label = "Closed", value = "c" } }
end

local function icons(names)
    local list = {}
    for _, s in ipairs(names) do table.insert(list, put("Icon", nil, { name = s })) end
    return row(list, { justify = "start" })
end

-- ============================================================ classes

-- The Video row's own bar: a play button, a seek Slider, the time, a mute button and a volume Slider, below a Video with no controls of its own.
local function video_bar(state, data)
    local function clock(t) return string.format("%d:%02d", math.floor(t / 60), math.floor(t % 60)) end
    local v = state.video
    return col({
        put("Video", nil, {
            key = "driven", url = "file://" .. (data.cwd or "") .. "/.wheel/plugins/gallery/demo.mp4", height = 180, controls = false,
            playing = ui.computed(function() return v:get().playing end),
            seek = ui.computed(function() return v:get().seek end),
            volume = ui.computed(function() return v:get().volume end),
            muted = ui.computed(function() return v:get().muted end),
            playbackAction = { type = "video_playback" },
        }),
        row({
            put("Button", nil, { key = "play", action = { type = "video_toggle" },
                child = put("Icon", nil, { name = ui.computed(function() return if v:get().playing then "pause.fill" else "play.fill" end) }) }),
            put("Slider", nil, { key = "scrub", min = 0, on_change = { type = "video_seek" },
                value = ui.computed(function() return v:get().time end),
                max = ui.computed(function() return math.max(v:get().duration, 0.01) end),
                modifiers = { { frame = { maxWidth = "infinity" } } } }),
            txt(ui.computed(function() local p = v:get() return clock(p.time) .. " / " .. clock(p.duration) end), nil, { modifiers = { { monospacedDigit = true } } }),
            put("Button", nil, { key = "mute", variant = "borderless", action = { type = "video_mute" }, modifiers = { { accessibilityLabel = ui.computed(function() return if v:get().muted then "Unmute" else "Mute" end) } },
                child = put("Icon", nil, { name = ui.computed(function() return if v:get().muted then "speaker.slash" else "speaker.wave.2" end) }) }),
            put("Slider", nil, { key = "volume", min = 0, max = 1, on_change = { type = "video_volume" },
                value = ui.computed(function() return v:get().volume end),
                modifiers = { { frame = { width = 80 } }, { accessibilityLabel = "Volume" } } }),
        }, { align = "center" }),
    }, { align = "stretch", spacing = 6 })
end

local function content_class(data, state)
    local text_opts = {}
    table.insert(text_opts, { "no font: the page's 13 pt (SwiftUI's body font where a page sets none)", txt("Body") })
    for _, o in ipairs({
        { "h1", "font {size 28, bold}", "Heading 1" }, { "h2", "font {size 20, bold}", "Heading 2" },
        { "h3", "font {size 17, semibold}", "Heading 3" }, { "h4", "font {size 15, bold}", "Heading 4" },
        { "h5", "font {size 14, semibold}", "Heading 5" }, { "caption", "font {size 12}, foregroundStyle secondary", "Caption" },
    }) do
        table.insert(text_opts, { o[2], txt(o[3], o[1]) })
    end
    table.insert(text_opts, {
        "markdown: true reads inline Markdown (bold, italic, code, links)",
        txt("A **bold** word, an *italic* one, ~~struck~~, `code` and a [link](https://example.com).", nil, { markdown = true }),
    })
    table.insert(text_opts, {
        "markdown reads inline runs only: a line that would open a list, a heading or a task box stays as written",
        txt("- not a list\n# not a heading\n[x] not a task box", nil, { markdown = true }),
    })
    return klass("Content", "Static text and images. Apple's guidelines call read-only text a label: SwiftUI Text, AppKit NSTextField.", {
        { "Text", "Text", text_opts },
        { "Icon", "Image(systemName:)", {
            { "Lucide names: every client draws Wheel's icon set, Lucide, from SVG, the same on the Mac, the phone and Linux", icons({ "git-branch", "terminal", "folder-git-2", "bot", "sparkles", "layers" }) },
            { "SF Symbol names draw as their Lucide match; a .fill name whose icon is one closed shape draws filled", icons({ "play.fill", "stop.fill", "xmark", "checkmark.circle.fill", "xmark.circle.fill", "gearshape" }) },
            { "material names draw as their Lucide match too", icons({ "check", "close", "add", "delete", "edit", "home" }) },
            { "laptopcomputer and server.rack draw as Lucide's laptop and server", icons({ "laptopcomputer", "server.rack" }) },
            { "transport and edit names draw on both clients", icons({ "backward.end.fill", "forward.end.fill", "backward.frame", "forward.frame", "arrow.uturn.backward", "arrow.uturn.forward", "arrow.down.to.line", "eye.slash", "speaker.wave.2", "speaker.slash", "slider.horizontal.3", "scissors" }) },
            { "a name no client knows draws the red warning mark naming it", icons({ "no.such.icon" }) },
            { "a component no client knows draws the same mark", put("Nope", nil, {}) },
            { "an SF Symbol with no Lucide match draws as the platform's symbol: on the Mac and the phone; the red warning mark where wheeld draws the page", icons({ "figure.walk", "tortoise" }) },
        } },
        { "Image, Video, AudioPlayer", "Image, VideoPlayer", {
            { "each needs a URL", secondary("Image takes url and draws at its own pixel size, as SwiftUI's Image does; with resizable it takes the size it is offered, which scaledToFit, scaledToFill or aspectRatio shape (see Modifiers). VideoPlayer takes url and is as large as the frame it is given. A frame modifier sizes each and clipShape rounds it; the client sets neither.") },
            { "a file:// url names a file on wheeld's machine, which serves its bytes over HTTP (PNG, JPEG, GIF, WebP, SVG); this one is a macOS system PNG, 256 px, resizable and scaledToFit in a frame of maxWidth 64",
                put("Image", nil, { key = "dock", url = "file:///System/Library/CoreServices/Dock.app/Contents/Resources/url@2x.png", modifiers = { { resizable = true }, { scaledToFit = true }, { frame = { maxWidth = 64 } } } }) },
            { "an animated GIF, PNG or WebP plays at its own frame delays; this one is the gallery's spinner.webp (12 frames, 80 ms each), read from the project's .wheel/plugins/gallery link",
                put("Image", nil, { url = "file://" .. (data.cwd or "") .. "/.wheel/plugins/gallery/spinner.webp", modifiers = { { resizable = true }, { scaledToFit = true }, { frame = { maxWidth = 48 } } } }) },
            { "Video plays an http(s) url, or a file:// video or audio file AVFoundation plays (MP4, MOV, M4A, MP3) on wheeld's machine, fetched in byte ranges as it plays, with the player's own controls; this one is the gallery's demo.mp4 (3 s), `height` points tall",
                put("Video", nil, { url = "file://" .. (data.cwd or "") .. "/.wheel/plugins/gallery/demo.mp4", height = 180 }) },
            { "controls false draws the picture alone; playing plays or pauses it when it differs from what the player last did, and seek moves it to that second when its value changes; playbackAction is raised with time, duration (seconds) and playing when it is ready, about 4 times a second while it plays, and when it starts, stops or jumps. volume (0 to 1) and muted set how loud it plays. Here the page's own bar sits below it: a play button, a Slider that seeks, the time, a mute button and a volume Slider",
                video_bar(state, data) },
        } },
    })
end

local function controls_class()
    return klass("Buttons", "Run an action. The label is a child component.", {
        { "Button", "Button", {
            { "variant default", button(txt("Default")) },
            { "variant primary", button(txt("Primary"), "primary") },
            { "variant borderless", button(txt("Borderless"), "borderless") },
            { "action copy {text}: puts the text on the pasteboard in the client, calls no tool, shows a tick for 1.5 s",
                put("Button", nil, { child = txt("Copy ids"), action = { copy = { text = "a-1 b-2" } }, variant = "borderless" }) },
            { "action copy {image}: puts the picture at the url on the pasteboard, read through wheeld as an Image's is; the same tick",
                put("Button", nil, { child = txt("Copy picture"), action = { copy = { image = "file:///System/Library/CoreServices/Dock.app/Contents/Resources/url@2x.png" } }, variant = "borderless" }) },
            { "label is an Icon", button(put("Icon", nil, { name = "play.fill" })) },
            { "label is Icon and Text", button(row({ put("Icon", nil, { name = "play.fill" }), txt("Run build") }, { justify = "start" })) },
        } },
    })
end

local function inputs_class()
    return klass("Selection and input", "Values the person sets.", {
        { "TextField", "TextField, SecureField, TextEditor", {
            { "shortText: SwiftUI's own field, a bezel on the Mac and none on the iPhone", put("TextField", nil, { label = "Name", value = "", variant = "shortText" }) },
            { "textFieldStyle plain, padding, background, clipShape, overlay: a filled box", put("TextField", nil, { label = "Name", value = "", variant = "shortText", modifiers = FIELD_BOX }) },
            { "longText: a TextEditor, as tall as its text; frame minHeight 60 here", put("TextField", nil, { label = "Notes", value = "", variant = "longText", modifiers = { { frame = { minHeight = 60 } } } }) },
            { "number", put("TextField", nil, { label = "Count", value = "12", variant = "number" }) },
            { "obscured", put("TextField", nil, { label = "Token", value = "secret", variant = "obscured" }) },
        } },
        { "CheckBox", "Toggle", {
            { "off", put("CheckBox", nil, { label = "Show closed", value = false }) },
            { "on", put("CheckBox", nil, { label = "Show closed", value = true }) },
        } },
        { "ChoicePicker", "Picker", {
            { "mutuallyExclusive", put("ChoicePicker", nil, { label = "Filter", options = opts(), value = { "b" }, variant = "mutuallyExclusive" }) },
            { "multipleSelection", put("ChoicePicker", nil, { label = "Filter", options = opts(), value = { "a", "c" }, variant = "multipleSelection" }) },
            { "displayStyle checkbox", put("ChoicePicker", nil, { label = "Filter", options = opts(), value = { "a" }, variant = "multipleSelection", displayStyle = "checkbox" }) },
            { "displayStyle chips: one toggle button per option (several can be on)", put("ChoicePicker", nil, { label = "Filter", options = opts(), value = { "a" }, variant = "multipleSelection", displayStyle = "chips" }) },
            { "mutuallyExclusive, displayStyle chips: a segmented control at every width; a page wanting a menu when it does not fit sends a ViewThatFits of both", put("ChoicePicker", nil, { label = "Filter", options = opts(), value = { "a" }, variant = "mutuallyExclusive", displayStyle = "chips" }) },
            { "displayStyle menu, or no style: a menu, as wide as its widest option; a frame or fixedSize modifier sets its width", put("ChoicePicker", nil, { label = "Filter", options = opts(), value = { "a" }, variant = "mutuallyExclusive", displayStyle = "menu" }) },
            { "Action provider", put("ChoicePicker", nil, { label = "Action provider", options = { { label = "Default agent", value = "default" }, { label = "Claude", value = "claude" }, { label = "Codex", value = "codex" } }, value = { "default" }, variant = "mutuallyExclusive", displayStyle = "menu", modifiers = { { fixedSize = true } } }) },
            { "filterable", put("ChoicePicker", nil, { label = "Filter", options = opts(), value = { "a" }, variant = "mutuallyExclusive", filterable = true }) },
        } },
        { "Slider", "Slider", {
            { "min 0, max 10, value 4", put("Slider", nil, { label = "Volume", value = 4, min = 0, max = 10 }) },
            { "two in a Column: dragging one moves only that one", col({ put("Slider", nil, { label = "Bass", value = 2, min = 0, max = 10 }), put("Slider", nil, { label = "Treble", value = 8, min = 0, max = 10 }) }) },
            { "step 5 snaps the value to 0, 5, 10 ... 100; onEditingChanged = {type} is raised with editing = true when a press lands and editing = false with the value the thumb stopped at when it ends", put("Slider", nil, { value = 50, min = 0, max = 100, step = 5, onEditingChanged = { type = "slider_edit" } }) },
            { "controlSize mini, small and regular (modifier): a smaller track and thumb; no label takes no room", col({
                put("Slider", nil, { value = 5, min = 0, max = 10, modifiers = { { controlSize = "mini" } } }),
                put("Slider", nil, { value = 5, min = 0, max = 10, modifiers = { { controlSize = "small" } } }),
                put("Slider", nil, { value = 5, min = 0, max = 10, modifiers = { { controlSize = "regular" } } }),
            }) },
        } },
        { "DateTimeInput", "DatePicker", {
            { "date", put("DateTimeInput", nil, { label = "Due", value = "2026-11-06", enableDate = true, enableTime = false }) },
            { "time", put("DateTimeInput", nil, { label = "At", value = "2026-11-06T14:30:00", enableDate = false, enableTime = true }) },
            { "date and time", put("DateTimeInput", nil, { label = "When", value = "2026-11-06T14:30:00", enableDate = true, enableTime = true }) },
        } },
    })
end

local JUSTIFY = { "start", "center", "end", "spaceBetween", "spaceEvenly" }
local ALIGN = { "start", "center", "end" }

local function pinned_list()
    local secs = {}
    for _, f in ipairs({ "a.rs", "b.rs", "c.rs" }) do
        local lines = {}
        for i = 1, 8 do
            table.insert(lines, txt(f .. " line " .. i, nil, { modifiers = { { font = { size = 11, design = "monospaced" } } } }))
        end
        table.insert(secs, put("Section", lines, {
            header = row({ txt(f, nil, { modifiers = { { fontWeight = "semibold" } } }) }, {
                justify = "start",
                modifiers = { { padding = { 4, 8 } }, { frame = { maxWidth = "infinity", alignment = "leading" } }, { background = "controlBackground" } },
            }),
        }))
    end
    return put("List", secs, {
        spacing = 0,
        pinnedViews = { "sectionHeaders" },
        scrollTo = 2,
        modifiers = { { frame = { height = 140 } } },
    })
end

-- A keyed Column of fields drawn by ui.each over the `order` state: Reverse sets the state, the Column's children are
-- written in the new order, and each field keeps what was typed in it, because its key (not its place) is its identity.
local function keyed_list(state)
    local fields = ui.each(state.order, nil, function(_, k)
        return put("TextField", nil, { label = "Field " .. k, modifiers = { { frame = { width = 180 } } } })
    end)
    return col({ col({ fields }, { key = "keyed", align = "start" }), put("Button", nil, { child = txt("Reverse"), action = { type = "reverse" } }) }, { align = "start" })
end

-- A Text bound to a ui.computed of the `count` state: Add sets the state, and only that Text's text is written.
local function bound_counter(state)
    local label = ui.computed(function() return "Count " .. state.count:get() end)
    return row({ txt(label, nil, { modifiers = { { monospacedDigit = true }, { frame = { width = 90, alignment = "leading" } } } }),
        put("Button", nil, { child = txt("Add"), action = { type = "inc" } }) }, { justify = "start" })
end

local function state_class(state)
    return klass("Bound state", "A view that binds a ui.state or ui.computed runs once; a change writes only the properties and child lists that read it.", {
        { "ui.computed", "@State", {
            { "a Text whose text is a ui.computed reading the count state; Add sets the state from update, and the view does not run again",
                bound_counter(state) },
        } },
        { "ui.each", "ForEach", {
            { "ui.each(state, key, fn) over a list of keys; type in a field, then Reverse; each field moves with its text, and fn ran once per key",
                keyed_list(state) },
        } },
    })
end

-- A column holding a List longer than any pane here, a fixed width wide or all the width left.
local function side_list(name, width)
    local rows = {}
    for i = 1, 20 do rows[i] = txt(name .. " " .. i) end
    local frame = if width then { width = width, maxHeight = "infinity", alignment = "topLeading" } else { maxWidth = "infinity", maxHeight = "infinity", alignment = "topLeading" }
    return col({ put("List", rows, { spacing = 2 }) }, { modifiers = { { frame = frame }, { overlay = { stroke = "separator" } } } })
end

local function layout_class()
    local row_opts = {}
    for _, j in ipairs(JUSTIFY) do
        table.insert(row_opts, { "justify " .. j, row({ txt("one"), txt("two"), txt("three") }, { justify = j }) })
    end
    table.insert(row_opts, { "spacing 24", row({ txt("one"), txt("two"), txt("three") }, { justify = "start", spacing = 24 }) })
    table.insert(row_opts, { "justify start with two Dividers, which take the width: they share all of it, half each, and the space after them gets none", row({ put("Divider"), put("Divider") }, { justify = "start" }) })

    local col_opts = {}
    for _, a in ipairs(ALIGN) do
        table.insert(col_opts, { "align " .. a, col({ txt("short"), txt("a longer line") }, { align = a }) })
    end
    table.insert(col_opts, { "no frame: as wide as its widest child", col({ txt("short"), txt("a longer line") }, { modifiers = { { padding = 4 }, { overlay = { stroke = "separator" } } } }) })
    table.insert(col_opts, { "frame maxWidth infinity: takes the width offered", col({ txt("short"), txt("a longer line") }, {
        modifiers = { { frame = { maxWidth = "infinity", alignment = "leading" } }, { padding = 4 }, { overlay = { stroke = "separator" } } },
    }) })
    local boxes = {}
    for _ = 1, 2 do
        table.insert(boxes, col({ txt("128", "h4"), secondary("Ready") }, {
            align = "start",
            modifiers = { { padding = { 7, 8 } }, { overlay = { stroke = "separator", cornerRadius = 8 } }, { frame = { maxWidth = "infinity", alignment = "leading" } } },
        }))
    end
    table.insert(col_opts, { "in a row beside a Table: keeps its own height", row(boxes, { justify = "start" }) })

    table.insert(row_opts, { "Columns holding Lists, in a Column with a frame height: the Row and each List take the height the footer leaves",
        col({ row({ side_list("folders", 100), side_list("songs", nil) }, { spacing = 8, align = "start" }), txt("footer", "caption") }, { spacing = 4, modifiers = { { frame = { height = 140 } } } }) })

    return klass("Containers and layout", "Arrange other components.", {
        { "Row", "HStack", row_opts },
        { "Column", "VStack", col_opts },
        { "List", "List", {
            { "vertical, with a frame height here: that tall, scrolling itself; with no frame a vertical List fills the pane under the rest of the page, which then stays put (a Luau agent view keeps its composer under its transcript this way)",
                put("List", { txt("alpha"), txt("beta"), txt("gamma") }, { direction = "vertical", modifiers = { { frame = { height = 80 } } } }) },
            { "horizontal", put("List", { txt("alpha"), txt("beta"), txt("gamma") }, { direction = "horizontal" }) },
            { "horizontal, wider than the pane: each part keeps its own width and the List scrolls sideways", put("List", (function()
                local cells = {}
                for i = 1, 12 do
                    -- A thumbnail strip's cell: a borderless Button around an outlined ZStack around a framed card.
                    local card = col({ txt("cell " .. i), txt("a card 160 pt wide whose text wraps onto a second line", "caption") },
                        { align = "start", spacing = 2, modifiers = { { padding = 6 }, { frame = { width = 160, alignment = "topLeading" } } } })
                    cells[i] = put("Button", nil, { key = "cell" .. i, variant = "borderless", action = { type = "noop" },
                        child = put("ZStack", { card }, { modifiers = { { overlay = { stroke = "separator", cornerRadius = 8, lineWidth = 1 } } } }) })
                end
                return cells
            end)(), { direction = "horizontal", spacing = 6 }) },
            { "in a Column with a frame height: the List takes the height the Column's other children leave and scrolls, so the footer stays at the bottom",
                put("Column", { txt("header"), put("List", { txt("row 1"), txt("row 2"), txt("row 3"), txt("row 4"), txt("row 5"), txt("row 6"), txt("row 7"), txt("row 8") }, { spacing = 4, modifiers = { { frame = { maxWidth = "infinity" } } } }), txt("footer", "caption") },
                    { spacing = 4, modifiers = { { frame = { height = 120 } } } }) },
            { "a long vertical List lays out and draws only the rows near what shows, so 100 rows cost what a screenful does; a row keeps its place by its key when rows are added or removed around it",
                put("List", (function()
                    local rows = {}
                    for i = 1, 100 do rows[i] = txt("row " .. i) end
                    return rows
                end)(), { spacing = 4, modifiers = { { frame = { height = 120 } } } }) },
            { "pinnedViews sectionHeaders, scrollTo: each Section's header stays at the top while its rows scroll; scrollTo names the child scrolled to the top when it changes, by its key or its place (here the second section)",
                pinned_list() },
        } },
        { "ViewThatFits", "ViewThatFits", {
            { "in horizontal: the first child whose ideal width fits; the first here has idealWidth 640, so it shows only when the space is at least 640 pt",
                put("ViewThatFits", {
                    txt("At least 640 pt across: this one", nil, { modifiers = { { frame = { minWidth = 640, idealWidth = 640, maxWidth = "infinity", alignment = "leading" } }, { padding = 8 }, { overlay = { stroke = "green" } } } }),
                    txt("Under 640 pt: this one", nil, { modifiers = { { padding = 8 }, { overlay = { stroke = "orange" } } } }),
                }, { ["in"] = "horizontal" }) },
            { "a row with a segmented control, then the same row with a menu: which one shows depends on the width alone when the neighbour has a fixed width",
                put("ViewThatFits", {
                    row({
                        put("ChoicePicker", nil, { label = "Scope", options = opts(), value = { "a" }, variant = "mutuallyExclusive", displayStyle = "chips", modifiers = { { fixedSize = { horizontal = true } } } }),
                        txt("3 files  +12 −4", nil, { modifiers = { { monospacedDigit = true }, { frame = { width = 160, alignment = "trailing" } } } }),
                    }, { justify = "spaceBetween" }),
                    row({
                        put("ChoicePicker", nil, { label = "Scope", options = opts(), value = { "a" }, variant = "mutuallyExclusive", displayStyle = "menu", modifiers = { { fixedSize = true } } }),
                        txt("3 files  +12 −4", nil, { modifiers = { { monospacedDigit = true }, { frame = { width = 160, alignment = "trailing" } } } }),
                    }, { justify = "spaceBetween" }),
                }, { ["in"] = "horizontal" }) },
        } },
        { "Card", "GroupBox", {
            { "one child", put("Card", nil, { child = col({ txt("Inside a card", "h4"), secondary("Body text") }, {
                align = "start",
                modifiers = { { padding = 12 }, { frame = { maxWidth = "infinity", alignment = "leading" } } },
            }) }) },
        } },
        { "Divider", "Divider", {
            { "horizontal", col({ txt("above"), put("Divider", nil, { axis = "horizontal" }), txt("below") }, { align = "start" }) },
            { "vertical", row({ txt("left"), put("Divider", nil, { axis = "vertical" }), txt("right") }, { justify = "start" }) },
        } },
        { "Spacer", "Spacer", {
            { "in a Row: pushes what follows to the far end", row({ txt("left"), put("Spacer"), txt("right") }) },
        } },
    })
end

local function nav_class()
    return klass("Navigation and presentation", "Switch between or reveal content.", {
        { "Tabs", "TabView", {
            { "three tabs", put("Tabs", nil, { tabs = {
                { title = "One", child = txt("First pane") },
                { title = "Two", child = txt("Second pane") },
                { title = "Three", child = txt("Third pane") },
            } }) },
            { "systemImage per tab shows the icon beside the title; selection = a tab's key (its title when it has no key) and on_change = {type} make the choice the script's: pressing a tab raises on_change with value = that key and the tab shown is the one selection names",
                put("Tabs", nil, { selection = "cut", on_change = { type = "tab" }, tabs = {
                    { key = "media", title = "Media", systemImage = "film", child = txt("Media pane") },
                    { key = "cut", title = "Cut", systemImage = "scissors", child = txt("Cut pane, held by selection") },
                } }) },
        } },
        { "LazyVGrid", "LazyVGrid", {
            { "columns = {{adaptive = {minimum = 100}}}: as many equal columns of at least 100 as the width holds, wrapped (four to a row at 460 pt wide, two at 250)", put("LazyVGrid", { txt("1"), txt("2"), txt("3"), txt("4"), txt("5"), txt("6"), txt("7"), txt("8"), txt("9"), txt("10") }, { spacing = 8, columns = { { adaptive = { minimum = 100 } } } }) },
            { "three flexible entries always draw three equal columns", put("LazyVGrid", { txt("a"), txt("b"), txt("c"), txt("d") }, { spacing = 8, columns = { { flexible = {} }, { flexible = {} }, { flexible = {} } } }) },
        } },
        { "Modal", "sheet", {
            { "button opens content in a sheet with a title bar and Done (`title`); the sheet is as large as its content, here padding 20 and frame minWidth 380, minHeight 420, and is the container of a view with containerRelativeFrame inside it, which takes its share of the sheet's width (the half-width bar)",
                put("Modal", nil, {
                    title = "Details",
                    trigger = button(txt("Open")),
                    content = col({ txt("Modal title", "h3"), txt("The modal's content."),
                        col({}, { key = "sheet-half", modifiers = { { containerRelativeFrame = { axes = "horizontal", count = 2 } }, { frame = { height = 20 } }, { background = "controlBackground" } } }) }, { modifiers = { { padding = 20 }, { frame = { minWidth = 380, minHeight = 420, alignment = "topLeading" } }, { font = { size = 13 } } } }),
                }) },
            { "presented true: dims its own pane and draws a card as wide as the pane inside a 24 pt margin, with a Close icon in the top right corner that the content keeps 22 pt clear of, and no padding of its own: the page pads the content (a click on the dimmed pane and Esc close it too; the footer holds only actions); dismissAction is raised on close; actions (component ids) draw in the footer left of Close; not shown",
                secondary("Modal with presented=true, dismissAction and actions: [button ids], children are the card's content.") },
        } },
    })
end

-- ---- modifiers table: modifier, arguments, example
local function mod(t, ...)
    return txt(t, nil, { modifiers = { ... } })
end

local MW = { 150, 250 }

local function mcell(content, i)
    local mods
    if i < #MW then
        mods = { { frame = { width = MW[i + 1], alignment = "leading" } } }
    else
        mods = { { frame = { maxWidth = "infinity", alignment = "leading" } } }
    end
    table.insert(mods, { padding = { vertical = 8, trailing = 12 } })
    return col({ content }, { align = "start", modifiers = mods })
end

local function mrow(name, args, ex)
    return fits(col({
        row({
            mcell(txt(name, nil, { modifiers = { { fontWeight = "semibold" } } }), 0),
            mcell(secondary(args, "caption"), 1),
            mcell(ex, 2),
        }, { justify = "start", align = "start" }),
        put("Divider"),
    }), stacked({ txt(name, nil, { modifiers = { { fontWeight = "semibold" } } }), secondary(args, "caption"), ex }))
end

-- The gallery's 486x1018 picture, resizable and shaped by `shape`, filling a 240x160 box that crops what overflows.
local function sized_box(key, data, shape)
    return col({
        put("Image", nil, { key = key, url = "file://" .. (data.cwd or "") .. "/.wheel/plugins/gallery/tall.png", modifiers = {
            { resizable = true }, shape, { frame = { maxWidth = "infinity", maxHeight = "infinity", alignment = "center" } },
        } }),
    }, { key = key .. "-box", modifiers = { { frame = { width = 240, height = 160 } }, { background = "controlBackground" }, { clipShape = { cornerRadius = 0 } } } })
end

local function modifiers_class(state, data)
    local head = {}
    for i, t in ipairs({ "Modifier", "Arguments", "Example" }) do
        table.insert(head, mcell(secondary(t, "caption", { modifiers = { { fontWeight = "semibold" } } }), i - 1))
    end
    local colours = {}
    for _, c in ipairs({ "red", "orange", "green", "blue", "purple", "tint" }) do
        table.insert(colours, mod(c, { foregroundStyle = c }))
    end
    local mrows = {
        fits(col({ row(head, { justify = "start", align = "start" }), put("Divider") }), col({})),
        mrow("font", "a text style (caption, headline...) or {size, weight, design}", mod("monospaced 13", { font = { size = 13, design = "monospaced" } })),
        mrow("fontWeight", "light ... heavy", mod("semibold", { fontWeight = "semibold" })),
        mrow("monospacedDigit", "true", col({ mod("1111", { monospacedDigit = true }), mod("8888", { monospacedDigit = true }) }, { align = "start" })),
        mrow("tracking, textCase", "points; uppercase or lowercase", mod("heading", { tracking = 2 }, { textCase = "uppercase" }, { font = "caption" })),
        mrow("lineLimit", "a number", mod("A long line of text that is cut off where it stops fitting", { lineLimit = 1 })),
        mrow("multilineTextAlignment", "leading, center, trailing", mod("Right-aligned across a wide frame", { multilineTextAlignment = "trailing" }, { frame = { maxWidth = "infinity", alignment = "trailing" } })),
        mrow("textSelection", "on everywhere; false keeps a view's text from being selected", col({
            txt("Drag over this text and press ⌘C"),
            mod("This text cannot be selected", { textSelection = false }),
        }, { align = "start" })),
        mrow("foregroundStyle", "primary, secondary, tertiary, red, orange, yellow, green, mint, teal, cyan, blue, indigo, purple, pink, brown, gray, black, white, tint", row(colours, { justify = "start" })),
        mrow("background", "a colour name, or separator, windowBackground, controlBackground, textBackground, or a CSS colour", mod("controlBackground", { padding = 8 }, { background = "controlBackground" })),
        mrow("overlay lineWidth", "overlay = {stroke, cornerRadius?, lineWidth?}: the stroke is lineWidth points wide (1 when absent)", mod("lineWidth 3", { padding = 8 }, { overlay = { stroke = "blue", cornerRadius = 8, lineWidth = 3 } })),
        mrow("truncationMode", "head, middle or tail (a one-line Text cut where it stops fitting; the Mac cuts there, the iPhone follows lineLimit)", mod("A very long clip name that will not fit in this frame.mov", { lineLimit = 1 }, { truncationMode = "middle" }, { frame = { width = 160 } })),
        mrow("tint on a primary Button", "tint colours the fill of a variant primary Button", put("Button", nil, { child = txt("Export"), action = act(), variant = "primary", modifiers = { { tint = "red" } } })),
        mrow("CSS colours", "foregroundStyle, background, tint and overlay stroke take #rgb, #rgba, #rrggbb, #rrggbbaa, rgb() and rgba() beside the names", row({
            mod("#1c1f26", { padding = 8 }, { foregroundStyle = "rgba(255,255,255,0.6)" }, { background = "#1c1f26" }),
            mod("stroke #ffcc00", { padding = 8 }, { overlay = { stroke = "#ffcc00", cornerRadius = 6 } }),
        }, { justify = "start" })),
        mrow("padding", "n, [vertical, horizontal], [top, right, bottom, left], {horizontal, vertical, top, ...}", col({
            mod("padding 12", { padding = 12 }, { overlay = { stroke = "separator" } }),
            mod("[4, 16]", { padding = { 4, 16 } }, { overlay = { stroke = "separator" } }),
        }, { align = "start" })),
        mrow("frame", "{width, height, minWidth, idealWidth, maxWidth, minHeight, idealHeight, maxHeight, alignment}; a max may be infinity; maxHeight infinity on a view not inside a fixed height makes the page fill the pane instead of scrolling (the view centres in the pane with alignment center); an ideal is the size a ViewThatFits measures", mod("width 120", { frame = { width = 120, alignment = "leading" } }, { overlay = { stroke = "separator" } })),
        mrow("resizable", "true: an Image takes the size it is offered, larger than its own pixels too; here a 256 px picture in a frame of width 320 and height 280 fills it, stretched, from its top",
            put("Image", nil, { key = "stretch", url = "file:///System/Library/CoreServices/Dock.app/Contents/Resources/url@2x.png", modifiers = {
                { resizable = true }, { frame = { width = 320, height = 280, alignment = "center" } }, { overlay = { stroke = "separator" } },
            } })),
        mrow("resizable, scaledToFit", "true: an Image takes the size it is offered (resizable), then the largest of its own shape inside it; here a 486x1018 picture in frame maxWidth and maxHeight infinity, in a 240x160 box: drawn whole, 160 tall",
            sized_box("fit-tall", data, { scaledToFit = true })),
        mrow("scaledToFill", "true: the smallest of its shape that covers the offer; the box's clipShape crops the rest",
            sized_box("fill-tall", data, { scaledToFill = true })),
        mrow("aspectRatio", "{ratio?, contentMode: fit | fill}: ratio is width over height, the content's own when absent; here ratio 2 fit, in a 120x120 frame",
            put("Column", nil, { modifiers = {
                { frame = { maxWidth = "infinity", maxHeight = "infinity" } }, { background = "controlBackground" },
                { aspectRatio = { ratio = 2, contentMode = "fit" } }, { frame = { width = 120, height = 120 } }, { overlay = { stroke = "separator" } },
            } })),
        mrow("onGeometryChange", "a table raised with width and height, in points, when the view first lays out and whenever its size changes, as SwiftUI's onGeometryChange(for: CGSize.self); here a box as wide as its cell and 32 tall, showing what it was told. A size the view takes because of its own report arrives a frame later",
            col({ secondary(ui.computed(function()
                local g = state.geometry:get()
                return string.format("onGeometryChange: %g x %g", g.width, g.height)
            end), "caption") }, { key = "geometry-box", modifiers = {
                { frame = { maxWidth = "infinity", height = 32, alignment = "center" } }, { background = "controlBackground" }, { onGeometryChange = { type = "geometry" } },
            } })),
        mrow("containerRelativeFrame", "{axes: horizontal, vertical or a list of both; count, span, spacing, alignment}: a length relative to the view's container, as SwiftUI's: on each axis the nearest List, Form, Table, Tabs, NavigationStack or split view column whose length there is not its content's, else the pane; here three boxes in a horizontal List, each count 2, spacing 8, so two fill the List's width",
            put("List", {
                mod("one", { containerRelativeFrame = { axes = "horizontal", count = 2, spacing = 8 } }, { frame = { height = 32 } }, { background = "controlBackground" }),
                mod("two", { containerRelativeFrame = { axes = "horizontal", count = 2, spacing = 8 } }, { frame = { height = 32 } }, { background = "controlBackground" }),
                mod("three", { containerRelativeFrame = { axes = "horizontal", count = 2, spacing = 8 } }, { frame = { height = 32 } }, { background = "controlBackground" }),
            }, { key = "relative-list", direction = "horizontal", spacing = 8 })),
        mrow("layoutPriority", "a number; the view with the higher priority is offered space first", row({
            mod("priority 1", { layoutPriority = 1 }, { overlay = { stroke = "separator" } }),
            mod("priority 0", { layoutPriority = 0 }, { overlay = { stroke = "separator" } }),
        }, { justify = "start" })),
        mrow("fixedSize", "true, or {horizontal, vertical}", row({
            mod("keeps its whole width", { fixedSize = true }, { overlay = { stroke = "separator" } }),
            mod("squeezed", { lineLimit = 1 }, { frame = { width = 50 } }, { overlay = { stroke = "separator" } }),
        }, { justify = "start" })),
        mrow("truncationMode", "head, middle, tail (with lineLimit)", mod("plugins/gallery/panes/gallery.luau", { lineLimit = 1 }, { truncationMode = "head" }, { frame = { width = 160, alignment = "leading" } })),
        mrow("textFieldStyle", "automatic, plain, roundedBorder: for every TextField inside", put("TextField", nil, { label = "Plain", value = "", modifiers = { { textFieldStyle = "plain" }, { frame = { width = 180 } } } })),
        mrow("overlay", "{stroke: colour, cornerRadius}", mod("outlined, radius 8", { padding = 10 }, { overlay = { stroke = "separator", cornerRadius = 8 } })),
        mrow("clipShape", "{cornerRadius}", mod("clipped, radius 12", { padding = 10 }, { background = "controlBackground" }, { clipShape = { cornerRadius = 12 } })),
        mrow("clipShape", "{topLeadingRadius, topTrailingRadius, bottomLeadingRadius, bottomTrailingRadius}: SwiftUI's UnevenRoundedRectangle, each absent corner square",
            mod("top corners 12", { padding = 10 }, { background = "controlBackground" }, { clipShape = { topLeadingRadius = 12, topTrailingRadius = 12 } })),
        mrow("opacity", "0 to 1", mod("faded", { opacity = 0.4 })),
        mrow("offset", "{x, y}: points to move the view from where layout put it", mod("moved 20 right, 4 down", { offset = { x = 20, y = 4 } })),
        mrow("gesture, simultaneousGesture, highPriorityGesture", "each takes one gesture, as SwiftUI's: DragGesture {minimumDistance, onChanged, onEnded}: both closures raised with location, startLocation, translation and velocity, in the view's own points, and nothing is moved for the script, which moves the view with offset. On the phone a drag that starts on a view with a DragGesture never changes pane; LongPressGesture {minimumDuration, maximumDistance, onEnded}: raised once the press has been held; MagnifyGesture {onChanged, onEnded}: raised with magnification (the scale since the pinch began, 1 at the start) and startLocation, from a trackpad pinch or two fingers; RotateGesture {onChanged, onEnded}: raised with rotation in degrees from the trackpad (the Mac has no rotation event, so it never fires there); SpatialTapGesture is in the tap row",
            col({
                row({
                    mod("drag me", { padding = 8 }, { background = "controlBackground" }, { clipShape = { cornerRadius = 6 } },
                        { offset = ui.computed(function()
                            local d = state.drag:get()
                            return { x = d.x + d.dx, y = d.y + d.dy }
                        end) },
                        { gesture = { DragGesture = { onChanged = { type = "drag_changed" }, onEnded = { type = "drag_ended" } } } }),
                    col({ secondary("LongPressGesture: hold 1 s", "caption") }, { key = "long-box", modifiers = {
                        { frame = { width = 160, height = 36 } }, { background = "controlBackground" }, { clipShape = { cornerRadius = 6 } },
                        { simultaneousGesture = { LongPressGesture = { minimumDuration = 1, onEnded = { type = "long_pressed" } } } },
                    } }),
                    col({ secondary("MagnifyGesture: pinch here", "caption") }, { key = "magnify-box", modifiers = {
                        { frame = { width = 160, height = 36 } }, { background = "controlBackground" }, { clipShape = { cornerRadius = 6 } },
                        { gesture = { MagnifyGesture = { onChanged = { type = "magnified" }, onEnded = { type = "magnified" } } } },
                    } }),
                    col({ secondary("RotateGesture: rotate here", "caption") }, { key = "rotate-box", modifiers = {
                        { frame = { width = 160, height = 36 } }, { background = "controlBackground" }, { clipShape = { cornerRadius = 6 } },
                        { highPriorityGesture = { RotateGesture = { onChanged = { type = "rotated" }, onEnded = { type = "rotated" } } } },
                    } }),
                }, { justify = "start" }),
                secondary(ui.computed(function()
                    local d, g = state.drag:get(), state.gestures:get()
                    return string.format("dragged to %g, %g (velocity %g, %g), long presses: %d, rotation: %g degrees, magnification: %.2f", d.x + d.dx, d.y + d.dy, d.vx, d.vy, g.long, g.rotation, g.magnify or 1)
                end), "caption"),
            }, { align = "start" })),
        mrow("onHover, animation", "onHover: a table raised with hovering on enter and leave; animation {curve, duration, delay, value}: animates the modifiers before it when value changes",
            mod(ui.computed(function() return if state.hovered:get() then "pointer on me" else "fades 2 s after the pointer leaves" end),
                { padding = 8 }, { background = "controlBackground" },
                { clipShape = { cornerRadius = 6 } }, { opacity = ui.computed(function() return if state.hovered:get() then 1 else 0.3 end) },
                { animation = ui.computed(function()
                    local on = state.hovered:get()
                    return { curve = "easeOut", duration = 0.4, delay = if on then 0 else 2, value = on }
                end) },
                { onHover = { type = "hovered" } })),
        mrow("focusable, focused", "focusable: true, a click gives the view the keyboard and it draws the focus ring; focused: {value, action}, as SwiftUI's focused($binding): action raised with focused on gaining and losing the keyboard, value true moves the keyboard to the view inside its pane",
            col({
                row({
                    mod("First", { padding = 8 }, { background = "controlBackground" }, { clipShape = { cornerRadius = 6 } }, { focusable = true },
                        { focused = { value = ui.computed(function() return state.focus:get() == "first" end), action = { type = "focus", box = "first" } } }),
                    mod("Second", { padding = 8 }, { background = "controlBackground" }, { clipShape = { cornerRadius = 6 } }, { focusable = true },
                        { focused = { value = ui.computed(function() return state.focus:get() == "second" end), action = { type = "focus", box = "second" } } }),
                    put("Button", nil, { child = txt("Focus Second"), action = { type = "want_focus", box = "second" } }),
                    put("TextField", nil, { key = "focus-field", label = "A TextField", value = "", modifiers = { { frame = { width = 140 } },
                        { focused = { value = ui.computed(function() return state.focus:get() == "field" end), action = { type = "focus", box = "field" } } } } }),
                    put("Button", nil, { child = txt("Focus field"), action = { type = "want_focus", box = "field" } }),
                }, { justify = "start" }),
                secondary(ui.computed(function() return "holds the keyboard: " .. state.focus:get() end), "caption"),
            }, { align = "start" })),
        mrow("onKeyPress, onExitCommand, keyboardShortcut", "onKeyPress: {keys or characters, phases, action}, as SwiftUI's onKeyPress: action raised with key, characters, modifiers and phase while the view or one inside it holds the keyboard, and the key goes no further; onExitCommand: a table raised on Escape (macOS); keyboardShortcut: \"defaultAction\", \"cancelAction\", a character with Command, or {key, modifiers}, pressing the Button while its pane holds the keyboard; a defaultAction Button draws in the accent on macOS",
            col({
                row({
                    mod("Keys", { padding = 8 }, { background = "controlBackground" }, { clipShape = { cornerRadius = 6 } }, { focusable = true },
                        { onKeyPress = { keys = { "leftArrow", "rightArrow" }, action = { type = "key" } } },
                        { onKeyPress = { characters = "letters", phases = "down", action = { type = "key" } } },
                        { onExitCommand = { type = "exit" } }),
                    put("Button", nil, { child = txt("Bump ⌘B"), action = { type = "bump" }, modifiers = { { keyboardShortcut = { key = "b", modifiers = { "command" } } } } }),
                    put("Button", nil, { child = txt("Help ⌘?"), action = { type = "bump" }, modifiers = { { keyboardShortcut = "?" } } }),
                    put("Button", nil, { child = txt("Default"), action = { type = "bump" }, modifiers = { { keyboardShortcut = "defaultAction" } } }),
                }, { justify = "start" }),
                secondary(ui.computed(function()
                    return "last key: " .. state.last_key:get() .. ", bumps: " .. tostring(state.bumps:get())
                end), "caption"),
            }, { align = "start" })),
        mrow("onTapGesture, SpatialTapGesture", "onTapGesture: {count, action}, as SwiftUI's onTapGesture(count:perform:): action raised on the click that completes count (1 when absent), counted as the system's double-click interval says; gesture = {SpatialTapGesture = {count, onEnded}}: onEnded raised with x and y, where the tap landed in the view's own points; a control inside takes its own tap",
            col({
                row({
                    mod("Tap or double-tap", { padding = 8 }, { background = "controlBackground" }, { clipShape = { cornerRadius = 6 } },
                        { onTapGesture = { count = 2, action = { type = "tapped", count = 2 } } },
                        { onTapGesture = { action = { type = "tapped", count = 1 } } }),
                    col({ secondary("SpatialTapGesture: tap anywhere here", "caption") }, { key = "spatial-box", modifiers = {
                        { frame = { width = 160, height = 36 } }, { background = "controlBackground" }, { clipShape = { cornerRadius = 6 } },
                        { gesture = { SpatialTapGesture = { onEnded = { type = "spatial" } } } },
                    } }),
                }, { justify = "start" }),
                secondary(ui.computed(function()
                    local t, at = state.taps:get(), state.tap_at:get()
                    return string.format("single taps: %d, double taps: %d, spatial tap at: %s", t.single, t.double, at)
                end), "caption"),
            }, { align = "start" })),
        mrow("contextMenu", "a list of the page's own items, opened by a right-click or control-click (a long press on the iPhone): {label, action, checked?}, {label, menu = {...}} for a submenu, {divider = true}. An action does what a Button's does: a table for update, {copy = {text}}, {copy = {image = url}}, or {reveal = {url}} to show that file in Finder (macOS; a remote file's copy). The innermost view with a menu wins",
            mod("Right-click me", { padding = 8 }, { background = "controlBackground" }, { clipShape = { cornerRadius = 6 } }, { contextMenu = {
                { label = "Say hello", action = act() },
                { label = "Copy text", action = { copy = { text = "from a context menu" } } },
                { divider = true },
                { label = "More", menu = { { label = "Checked item", checked = true, action = act() } } },
            } })),
        mrow("disabled", "true", put("Button", nil, { child = txt("Disabled button"), action = act(), modifiers = { { disabled = true } } })),
        mrow("tint", "a colour name", put("Button", nil, { child = txt("Confirm"), variant = "primary", action = act(), modifiers = { { tint = "green" } } })),
        mrow("help, accessibilityLabel", "a string", put("Button", nil, { child = put("Icon", nil, { name = "play.fill" }), action = act(), modifiers = { { help = "Run build" }, { accessibilityLabel = "Run build" } } })),
        mrow("accessibilityAddTraits", "one SwiftUI trait name or a list (isButton, isHeader, isImage, isLink, isModal, isSelected, isToggle and the rest): what VoiceOver announces the view as; on the Mac a role, isModal the nearest one (a dialog), and the traits with no role (playsSound, updatesFrequently and the like) change nothing",
            mod("Section title", { accessibilityAddTraits = "isHeader" }, { accessibilityLabel = "Gallery section" })),
        mrow("(no hoverEffect)", "every control shows hover, pressed and focus with no call to the script; a borderless Button lights a rounded fill on macOS", row({
            put("Button", nil, { key = "hover-default", child = txt("Hover me"), variant = "borderless", action = act(), modifiers = { { padding = { 2, 5 } } } }),
            put("Button", nil, { child = txt("Bordered"), action = act() }),
            put("Button", nil, { child = txt("Disabled"), variant = "borderless", action = act(), modifiers = { { padding = { 2, 5 } }, { disabled = true } } }),
        }, { justify = "start" })),
        mrow("(no hoverEffect), frame maxWidth infinity", "a borderless Button that takes the width keeps its share of a Row under its hover fill", row({
            put("Button", nil, { key = "hover-wide-1", child = txt("Share one"), variant = "borderless", action = act(),
                modifiers = { { padding = 8 }, { frame = { maxWidth = "infinity", alignment = "leading" } }, { overlay = { stroke = "separator", cornerRadius = 8 } } } }),
            put("Button", nil, { key = "hover-wide-2", child = txt("Share two"), variant = "borderless", action = act(),
                modifiers = { { padding = 8 }, { frame = { maxWidth = "infinity", alignment = "leading" } }, { overlay = { stroke = "separator", cornerRadius = 8 } } } }),
        }, { spacing = 8 })),
        mrow("(no hoverEffect), frame and padding", "a borderless Button takes a click anywhere its hover lights, its frame and padding included", row({
            put("Button", nil, { key = "hit-icon", child = put("Icon", nil, { name = "chevron.left" }), variant = "borderless", action = act(),
                modifiers = { { frame = { width = 64, height = 48, alignment = "center" } }, { help = "Back" }, { accessibilityLabel = "Back" } } }),
            put("Button", nil, { key = "hit-text", child = txt("Padded"), variant = "borderless", action = act(), modifiers = { { padding = 16 } } }),
        }, { justify = "start" })),
        mrow("hoverEffect", "none: no hover feedback; highlight: the fill on any view, where the list puts it", row({
            put("Button", nil, { key = "hover-none", child = txt("No hover"), variant = "borderless", action = act(), modifiers = { { padding = { 2, 5 } }, { hoverEffect = "none" } } }),
            mod("Highlighted text", { padding = { 2, 5 } }, { hoverEffect = "highlight" }),
        }, { justify = "start" })),
        mrow("pointerStyle", "link: the pointing hand (macOS)", put("Button", nil, { child = txt("Pointing hand"), variant = "borderless", action = act(), modifiers = { { pointerStyle = "link" } } })),
        mrow("pointerStyle", "columnResize, rowResize, frameResize: the resize cursors (macOS)", put("Button", nil, { child = txt("Resize cursor"), variant = "borderless", action = act(), modifiers = { { pointerStyle = "columnResize" } } })),
        mrow("fileImporter", "presented opens the picker; the action gets paths on wheeld's machine (empty on cancel), and `error` for a file over that machine's upload limit", put("Button", nil, { child = txt("Choose files…"), action = act(), modifiers = { { fileImporter = { presented = false, allowsMultipleSelection = true, allowedContentTypes = { "movie", "audio" }, action = act() } } } })),
        mrow("draggable", "payload (a table; label names the Mac's drag chip), preview (a node: drawn on the iPhone, its text lines on the Mac's chip); dropped on a dropDestination for = payload", put("Column", { txt("Drag me") }, { align = "center", modifiers = { { padding = 10 }, { background = "#ffffff1f" }, { clipShape = { cornerRadius = 6 } }, { draggable = { payload = { item = 3, label = "item 3" } } } } })),
        mrow("dropDestination", "for = payload: the action gets payload, x and y; isTargeted gets targeted, and on the Mac x, y and payload again each time the pointer moves over the view", put("Column", { txt("Drop the dragged item here") }, { align = "center", modifiers = { { frame = { maxWidth = "infinity", minHeight = 48 } }, { background = "#ffffff1f" }, { clipShape = { cornerRadius = 6 } }, { dropDestination = { ["for"] = "payload", action = act(), isTargeted = act() } } } })),
        mrow("dropDestination", "files dropped on the view: action gets paths (on wheeld's machine), x and y; isTargeted gets targeted", put("Column", { txt("Drop files here") }, { align = "center", modifiers = { { frame = { maxWidth = "infinity", minHeight = 48 } }, { background = "#ffffff1f" }, { clipShape = { cornerRadius = 6 } }, { dropDestination = { ["for"] = "files", action = act(), isTargeted = act() } } } })),
        mrow("safeAreaInset, ignoresSafeArea", "a bar pinned to the foot of the page; on the iPhone its background runs under the home indicator, on the Mac it sits at the pane's foot", col({ txt("Page content ends above the bar") }, {
            align = "start",
            modifiers = {
                { safeAreaInset = { edge = "bottom", content = row({ txt("Bar at the foot") }, { modifiers = { { padding = 8 }, { frame = { maxWidth = "infinity" } }, { background = "gray" }, { ignoresSafeArea = { edges = { "bottom" } } } } }) } },
                { frame = { maxWidth = "infinity", height = 90, alignment = "topLeading" } },
            },
        })),
        mrow("(unknown name)", "draws a red marker", mod("bad modifier", { frobnicate = 1 })),
    }
    return boxed("Modifiers", "A modifiers list on any component; each entry is a SwiftUI modifier by its SwiftUI name.", mrows)
end

-- ---- SwiftUI's own controls under their SwiftUI names (ADR-0032)
local function mi(title)
    return put("Button", nil, { child = txt(title), action = act() })
end

local function chart_data()
    local rows = {}
    for i, d in { "Mon", "Tue", "Wed", "Thu" } do
        table.insert(rows, { d = d, n = 2 + i % 3 * 2, s = "green" })
        table.insert(rows, { d = d, n = i, s = "red" })
    end
    return { values = rows }
end

local function chart(mark, encoding)
    return put("Chart", nil, { mark = mark, data = chart_data(), encoding = encoding })
end

local function charts()
    local d = { field = "d", sort = false }
    local n = { field = "n", type = "quantitative" }
    local s = { field = "s" }
    local sum = { field = "n", type = "quantitative", aggregate = "sum" }
    return {
        { "bar, stacked", chart("bar", { x = d, y = n, color = s }) },
        { "bar, sideways", chart("bar", { y = d, x = n, color = s }) },
        { "bar, side by side", chart("bar", { x = d, y = n, color = s, xOffset = s }) },
        { "bar, 100%", chart("bar", { x = d, y = { field = "n", type = "quantitative", stack = "normalize" }, color = s }) },
        { "line with points", chart({ type = "line", point = true }, { x = d, y = n, color = s }) },
        { "area", chart("area", { x = d, y = n, color = s }) },
        { "point", chart("point", { x = d, y = n, color = s }) },
        { "layer: bar and limit line", put("Chart", nil, { data = chart_data(), layer = {
            { mark = "bar", encoding = { x = d, y = sum } },
            { mark = "rule", encoding = { y = { datum = 8 } } },
        } }) },
        { "text", put("Chart", nil, { data = chart_data(), layer = {
            { mark = "bar", encoding = { x = d, y = sum } },
            { mark = "text", encoding = { x = d, y = sum, text = sum } },
        } }) },
        { "arc", chart("arc", { theta = sum, color = s }) },
        { "arc, donut", chart({ type = "arc", innerRadius = 30 }, { theta = sum, color = d }) },
        { "rect (heatmap)", chart("rect", { x = d, y = s, color = sum }) },
        { "boxplot", chart("boxplot", { x = d, y = n }) },
        { "errorbar", chart("errorbar", { x = d, y = n }) },
    }
end

local function system_class()
    return klass("SwiftUI controls", "Standard controls the library lacks, named as SwiftUI names them (ADR-0032). A property is the initializer's argument; children are its content.", {
        { "ProgressView", "ProgressView", {
            { "value 0.4 of 1", put("ProgressView", nil, { title = "Uploading", value = 0.4, total = 1 }) },
            { "no value: spinner", put("ProgressView", nil, { title = "Working" }) },
        } },
        { "Gauge", "Gauge", {
            { "linearCapacity", put("Gauge", nil, { title = "Disk", value = 40, min = 0, max = 100 }) },
            { "accessoryCircular", put("Gauge", nil, { title = "CPU", value = 70, min = 0, max = 100, style = "accessoryCircular" }) },
        } },
        { "Menu", "Menu", {
            { "children are items", put("Menu", { mi("Copy"), put("Divider"), mi("Delete") }, { title = "Actions" }) },
            { "keepOpen: stays open while items are ticked (iOS only; a Mac menu closes after each tick)",
                put("Menu", { put("CheckBox", nil, { label = "One", value = true }), put("CheckBox", nil, { label = "Two", value = false }) }, { title = "Pick several", keepOpen = true }) },
        } },
        { "Link", "Link", {
            { "title, destination", put("Link", nil, { title = "Apple", destination = "https://apple.com" }) },
        } },
        { "Form, Section", "Form, Section", {
            { "grouped", put("Form", { put("Section", { put("Stepper", nil, { title = "Count", value = 3, min = 0, max = 10 }) }, { title = "Counts" }) }, { style = "grouped" }) },
            { "header and footer: component ids drawn as the Section's header and footer views",
                put("Form", { put("Section", { put("Stepper", nil, { title = "Count", value = 3, min = 0, max = 10 }) }, {
                    header = row({ put("Icon", nil, { name = "number" }), txt("Counts") }, { justify = "start" }),
                    footer = secondary("Between 0 and 10", "caption"),
                }) }, { style = "grouped" }) },
        } },
        { "LabeledContent", "LabeledContent", {
            { "value", put("LabeledContent", nil, { title = "Branch", value = "main" }) },
            { "children as content", put("LabeledContent", { txt("custom") }, { title = "Child" }) },
        } },
        { "Grid, GridRow", "Grid, GridRow", {
            { "two rows", put("Grid", { put("GridRow", { txt("a"), txt("b") }), put("GridRow", { txt("c"), txt("d") }) }, { horizontalSpacing = 16 }) },
        } },
        { "ZStack", "ZStack", {
            { "alignment (topLeading, top, topTrailing, leading, center, trailing, bottomLeading, bottom, bottomTrailing; default center): children layered, the first at the back",
                put("ZStack", { put("Column", { txt("back layer") }, { modifiers = { { frame = { height = 80 } }, { background = "soft" } } }),
                    put("Button", nil, { child = txt("floating"), action = act() }) }, { alignment = "topTrailing" }) },
        } },
        { "Stepper", "Stepper", {
            { "min 0, max 10, step 1", put("Stepper", nil, { title = "Count", value = 4, min = 0, max = 10, step = 1 }) },
        } },
        { "ColorPicker", "ColorPicker", {
            { "value #RRGGBB", put("ColorPicker", nil, { title = "Tint", value = "#3478F6" }) },
        } },
        { "Popover", "popover", {
            { "child 0 trigger, child 1 content; a press outside, Escape or another Popover opening closes it", row({
                put("Popover", { txt("Open popover"), txt("Popover content") }, { key = "pop-a" }),
                put("Popover", { txt("Open another"), txt("Other content") }, { key = "pop-b" }),
            }, { justify = "start" }) },
        } },
        { "Alert", "alert", {
            { "presented false; not shown", put("Alert", nil, {
                title = "Delete?", message = "This cannot be undone.", presented = false,
                buttons = { { title = "Delete", role = "destructive", action = act() }, { title = "Cancel", role = "cancel", action = act() } },
                dismissAction = act(),
            }) },
        } },
        { "ConfirmationDialog", "confirmationDialog", {
            { "presented false; not shown", put("ConfirmationDialog", nil, {
                title = "Discard?", presented = false,
                buttons = { { title = "Discard", role = "destructive", action = act() } },
                dismissAction = act(),
            }) },
        } },
        { "NavigationSplitView", "NavigationSplitView", {
            -- The surface's fixed height bounds the sidebar List's maxHeight infinity frame, so the gallery keeps scrolling.
            { "sidebar and detail", put("NavigationSplitView", { put("List", { txt("one"), txt("two") }, { modifiers = { { frame = { maxHeight = "infinity" } } } }), txt("Detail") }, { modifiers = { { frame = { height = 140 } } } }) },
        } },
        { "NavigationStack", "NavigationStack", {
            { "title", put("NavigationStack", { txt("Root") }, { title = "Stack", modifiers = { { frame = { height = 100 } } } }) },
        } },
        { "HSplitView, VSplitView", "HSplitView, VSplitView", {
            { "horizontal", put("HSplitView", { txt("left"), txt("right") }, { modifiers = { { frame = { height = 60 } } } }) },
            -- A part's frame minWidth is the least its divider leaves it.
            { "part minWidth 120", put("HSplitView", { txt("at least 120", nil, { modifiers = { { frame = { minWidth = 120 } } } }), txt("right") }, { modifiers = { { frame = { height = 60 } } } }) },
            { "a List in each part: both take the split view's height", put("Column", { put("HSplitView", { put("List", { txt("one"), txt("two"), txt("three"), txt("four"), txt("five"), txt("six") }), put("List", { txt("left"), txt("right") }) }) }, { modifiers = { { frame = { height = 100 } } } }) },
            { "vertical", put("VSplitView", { txt("top"), txt("bottom") }, { modifiers = { { frame = { height = 100 } } } }) },
        } },
        { "Toolbar", "toolbar", {
            { "child 0 content, rest items", put("Toolbar", { txt("Content"), mi("Item") }, { placement = "automatic" }) },
        } },
        { "Chart", "Chart", charts() },
        { "Map", "Map", {
            { "latitude, longitude, span, markers", put("Map", nil, { latitude = 40.7, longitude = -74.0, span = 0.2, markers = { { title = "NYC", latitude = 40.7, longitude = -74.0 } } }) },
        } },
        { "ShareLink", "ShareLink", {
            { "item", put("ShareLink", nil, { item = "https://apple.com", title = "Share" }) },
        } },
        { "PasteButton", "PasteButton", {
            { "raises action with text", put("PasteButton", nil, { action = act() }) },
        } },
    })
end

local function sample_columns(wide)
    return {
        { key = "id", label = "ID", width = 80, tree = false, wide = wide, sortable = true },
        { key = "title", label = "Title", tree = false, wide = false, sortable = true },
    }
end

local function sample_row(id, number, title, tone, view)
    local title_cell = { key = "title", text = title, view = view }
    if tone then title_cell.tone = tone end
    return { id = id, path = id, depth = 0, cells = { { key = "id", text = id .. "-" .. number, mono = true, size = 11, sort = number }, title_cell } }
end

local function tree_row(id, depth, kids, cells)
    return { id = id, path = id, depth = depth, kids = kids, collapsed = false, cells = cells }
end

local function table_class()
    return klass("Table", "SwiftUI's Table of rows under section titles; rows carry cells, an optional fold and a context menu; the page may own the sort and the selection.", {
        { "Table", "Table", {
            { "one section, five rows; a cell with view (any component) draws it in place of its text, and its text and sort still sort the column (a Link, a Button and a ProgressView here); a column with sortable: true sorts the rows of each section when its header is clicked, by each cell's sort (a number or a string) or its text, and the rows keep the page's order until a header is clicked; every column divider can be dragged (a column with a width keeps it and can be dragged narrower, at least 40 pt; a column with no width takes what is left); with a frame height it is that tall and scrolls itself; with none it fills the pane under the rest of the page, which then stays put; on a phone it is a list of the same rows; the ID column is wide, so under 640 pt the section title moves to Title",
                put("Table", nil, {
                    rowAction = act(), foldAction = act(),
                    columns = sample_columns(true),
                    sections = { { title = "Ready", count = 5, rows = {
                        sample_row("a", 1, "First row"),
                        sample_row("b", 2, "Second row", "ok"),
                        sample_row("c", 3, "Link", nil, put("Link", nil, { title = "A Link in a cell", destination = "https://github.com" })),
                        sample_row("d", 4, "Button", nil, put("Button", nil, { action = act(), child = txt("A Button in a cell") })),
                        sample_row("e", 5, "ProgressView", nil, put("ProgressView", nil, { value = 0.6, total = 1 })),
                    } } },
                    sort = { key = "id", asc = true }, empty = "None", modifiers = { { frame = { height = 160 } } },
                }) },
            { "sortAction: the page owns the order; the header arrow shows sort {key, asc}, a click raises sortAction with the new {key, asc} and the rows stay as sent until the page replies",
                put("Table", nil, {
                    rowAction = act(), foldAction = act(), sortAction = act(),
                    columns = sample_columns(false),
                    sections = { { title = "", count = 2, rows = {
                        sample_row("b", 2, "Sent first by the page"),
                        sample_row("a", 1, "Sent second"),
                    } } },
                    sort = { key = "id", asc = false }, empty = "None", modifiers = { { frame = { height = 160 } } },
                }) },
            { "selectAction and selected: the page owns the selection; the rows whose ids are in selected draw selected, a click, a shift-click range, a ⌘-click, a click on empty ground or Escape raises selectAction with {ids} (every row selected now), and a double-click or Return raises rowAction with the row's {id}; without selectAction a plain click raises rowAction",
                put("Table", nil, {
                    rowAction = act(), foldAction = act(), sortAction = act(), selectAction = act(), selected = { "a", "c" },
                    columns = sample_columns(false),
                    sections = { { title = "", count = 3, rows = {
                        sample_row("a", 1, "Selected by the page"),
                        sample_row("b", 2, "Not selected"),
                        sample_row("c", 3, "Selected by the page"),
                    } } },
                    sort = { key = "id", asc = true }, empty = "None", modifiers = { { frame = { height = 160 } } },
                }) },
            { "a tree column (tree: true) draws each row's fold control (▾, ▸ when collapsed; a click raises foldAction with its {path}) in a slot indent points wide, and moves the row in depth × indent points (indent 18 here); a cell's size, weight and mono set its font, and what it leaves out comes from the Table's font (13 pt here): mono size 11, size 12 weight semibold, plain",
                put("Table", nil, {
                    rowAction = act(), foldAction = act(), indent = 18,
                    columns = {
                        { key = "title", label = "Title", tree = true },
                        { key = "id", label = "ID", width = 90 },
                        { key = "state", label = "State", width = 80 },
                    },
                    sections = { { title = "", count = 3, rows = {
                        tree_row("p", 0, true, { { key = "title", text = "Parent" }, { key = "id", text = "w-1", mono = true, size = 11 }, { key = "state", text = "open", size = 12, weight = "semibold", tone = "ok" } }),
                        tree_row("c", 1, true, { { key = "title", text = "Child" }, { key = "id", text = "w-1.1", mono = true, size = 11 }, { key = "state", text = "blocked", size = 12, weight = "semibold", tone = "warn" } }),
                        tree_row("g", 2, false, { { key = "title", text = "Grandchild, no fold" }, { key = "id", text = "w-1.1.1", mono = true, size = 11 }, { key = "state", text = "done" } }),
                    } } },
                    empty = "None", modifiers = { { frame = { height = 130 } } },
                }) },
        } },
    })
end

-- ---- Canvas: an `ops` scene, in scene units, with each op kind and style
local CANVAS_SCENE = {
    { op = "path", d = { "M140 42 C 190 42, 190 118, 240 118" }, stroke = "muted", width = 1.5 },
    { op = "path", d = { "M80 64 Q 80 140 240 130" }, stroke = "accent", width = 1, dash = { 4, 3 } },
    { op = "rect", r = { { 20, 20, 120, 44 } }, fill = "fill", stroke = "ok", width = 1.5, radius = 6 },
    { op = "rect", r = { { 240, 96, 140, 44 } }, fill = "accentFill", stroke = "accent", width = 1, radius = 6 },
    { op = "circle", c = { { 200, 42, 14 } }, fill = "purple", opacity = 0.8 },
    { op = "rect", r = { { 300, 20, 60, 30 } }, fill = "#ff9f0a66", stroke = "warn", width = 2, px = true },
    { op = "text", t = { { 30, 36, "wheel-a" } }, size = 10, weight = "bold", mono = true, fill = "ok" },
    { op = "text", t = { { 30, 52, "Node A title" } }, size = 11 },
    { op = "text", t = { { 250, 118, "Node B: a long label cut to its box" } }, size = 11, maxw = 120 },
    { op = "text", t = { { 200, 72, "middle" } }, size = 10, anchor = "middle", fill = "muted" },
    { op = "text", t = { { 360, 64, "end" } }, size = 10, anchor = "end", fill = "faint" },
}

-- ---- Canvas: a drawn Canvas a script steers with pointerAction: one box that lights on hover,
-- opens on a click, pans with a drag past a few points or a scroll (two fingers on the phone) and
-- scales with a pinch. `state.canvas` holds what the pointer did.
local POINTER_BOX = { x = 40, y = 40, w = 120, h = 44 }
local POINTER_SLOP = 3

local function pointer_hit(c, x, y)
    local bx, by, k = POINTER_BOX.x + c.ox, POINTER_BOX.y + c.oy, c.scale or 1
    if x >= bx and x <= bx + POINTER_BOX.w * k and y >= by and y <= by + POINTER_BOX.h * k then return "box" end
    return nil
end

local function pointer(c, msg)
    if msg.kind == "move" then
        c.hover = pointer_hit(c, msg.x, msg.y)
    elseif msg.kind == "down" then
        c.press = { x = msg.x, y = msg.y, moved = false }
        c.pressed = "button " .. tostring(msg.button) .. ", clicks " .. tostring(msg.clicks) .. ", keys " .. table.concat(msg.modifiers or {}, "+")
        c.hover = pointer_hit(c, msg.x, msg.y)
    elseif msg.kind == "drag" then
        local p = c.press
        if p then
            if p.moved then
                c.ox += msg.dx
                c.oy += msg.dy
            elseif math.abs(msg.x - p.x) > POINTER_SLOP or math.abs(msg.y - p.y) > POINTER_SLOP then
                -- The first event past the slop carries the whole movement since the press.
                p.moved = true
                c.ox += msg.x - p.x
                c.oy += msg.y - p.y
            end
            if p.moved then c.hover = nil end
        end
    elseif msg.kind == "wheel" then
        c.ox += msg.dx
        c.oy += msg.dy
    elseif msg.kind == "magnify" then
        -- `magnification` is the scale since the pinch began, so the scale it began at is kept.
        if msg.phase == "began" then c.base = c.scale or 1 end
        c.scale = (c.base or 1) * msg.magnification
    elseif msg.kind == "up" then
        local p = c.press
        c.press = nil
        -- A press a second finger or the system took away is not a click.
        if p and not p.moved and not msg.cancelled then
            local id = pointer_hit(c, msg.x, msg.y)
            if id then c.open = id end
        end
        c.hover = pointer_hit(c, msg.x, msg.y)
    end
end

local function pointer_canvas(c, events)
    return ui.Canvas{
        key = "pointer", height = 160, on_pointer = { type = "pointer" },
        draw = function(ctx, w, h)
            -- The view is mounted, so the drawing runs again only when a state it read changes.
            events:get()
            ctx:translate(c.ox, c.oy)
            local k = c.scale or 1
            ctx:translate(POINTER_BOX.x, POINTER_BOX.y)
            ctx:scale(k, k)
            ctx:translate(-POINTER_BOX.x, -POINTER_BOX.y)
            local lit = c.hover == "box" or c.open == "box"
            ctx.fillStyle = if lit then "accentFill" else "fill"
            ctx.strokeStyle = if lit then "accent" else "muted"
            ctx.lineWidth = 1.5
            ctx:beginPath()
            ctx:roundRect(POINTER_BOX.x, POINTER_BOX.y, POINTER_BOX.w, POINTER_BOX.h, 6)
            ctx:fill()
            ctx:stroke()
            ctx.fillStyle = "fg"
            ctx.font = "12px sans-serif"
            ctx:fillText(if c.open == "box" then "box (open)" else "box", POINTER_BOX.x + 12, POINTER_BOX.y + 26)
            ctx:fillText(c.pressed or "press the box with a button or a key held", POINTER_BOX.x + 12, POINTER_BOX.y + 46)
        end,
    }
end

-- ---- Canvas: a 16x16 RGBA gradient, drawn from a buffer of its bytes
local function canvas_gradient()
    local w, h = 16, 16
    local px = buffer.create(w * h * 4)
    for y = 0, h - 1 do
        for x = 0, w - 1 do
            local i = (y * w + x) * 4
            buffer.writeu8(px, i, x * 255 // (w - 1))
            buffer.writeu8(px, i + 1, y * 255 // (h - 1))
            buffer.writeu8(px, i + 2, 128)
            buffer.writeu8(px, i + 3, 255)
        end
    end
    return px
end

local CANVAS_COMMANDS = {
    { "set", "fillStyle", "#33669933" }, { "rect", 0, 0, 640, 240 }, { "fill" },
    { "set", "strokeStyle", "accent" }, { "set", "lineWidth", 2 },
    { "beginPath" }, { "moveTo", 10, 30 }, { "lineTo", 60, 10 }, { "lineTo", 110, 30 }, { "stroke" },
    { "beginPath" }, { "moveTo", 130, 30 }, { "bezierCurveTo", 150, -10, 190, 70, 210, 30 }, { "stroke" },
    { "beginPath" }, { "moveTo", 230, 30 }, { "quadraticCurveTo", 260, -10, 290, 30 }, { "stroke" },
    { "set", "fillStyle", "ok" }, { "beginPath" }, { "arc", 330, 30, 20, 0, 4.2, false }, { "closePath" }, { "fill" },
    { "set", "fillStyle", "rgba(220, 60, 60, 0.8)" }, { "beginPath" }, { "arc", 390, 30, 20, 0, 4.2, true }, { "fill" },
    { "set", "fillStyle", "warn" }, { "beginPath" }, { "rect", 430, 10, 40, 40 }, { "fill" },
    { "set", "fillStyle", "purple" }, { "beginPath" }, { "roundRect", 490, 10, 60, 40, 12 }, { "fill" },
    { "set", "strokeStyle", "bad" }, { "set", "lineWidth", 1 }, { "beginPath" }, { "roundRect", 565, 10, 60, 40, 8 }, { "stroke" },
    { "save" }, { "set", "globalAlpha", 0.35 }, { "set", "fillStyle", "#f80" }, { "beginPath" }, { "rect", 20, 80, 60, 40 }, { "fill" },
    { "translate", 50, 0 }, { "beginPath" }, { "rect", 20, 80, 60, 40 }, { "fill" }, { "restore" },
    { "save" }, { "translate", 200, 100 }, { "rotate", 0.4 }, { "set", "fillStyle", "accent" }, { "beginPath" }, { "rect", -30, -15, 60, 30 }, { "fill" }, { "restore" },
    { "save" }, { "translate", 300, 80 }, { "scale", 2, 1 }, { "set", "strokeStyle", "fg" }, { "set", "lineWidth", 2 }, { "beginPath" }, { "arc", 20, 20, 15, 0, 6.2832, false }, { "stroke" }, { "restore" },
    { "set", "fillStyle", "line" }, { "beginPath" }, { "rect", 20, 150, 150, 26 }, { "fill" },
    { "set", "fillStyle", "fg" }, { "set", "font", "bold 13px sans-serif" }, { "fillText", "fillText, bold", 28, 168 },
    { "set", "font", "italic 12px serif" }, { "set", "fillStyle", "muted" }, { "fillText", "italic serif", 190, 168 },
    { "set", "font", "11px monospace" }, { "fillText", "monospace", 300, 168 },
    { "drawImage", canvas_gradient(), 16, 16, 20, 190, 16, 16 },
    { "drawImage", canvas_gradient(), 16, 16, 50, 190, 48, 48 },
    { "set", "font", "10px sans-serif" }, { "set", "fillStyle", "faint" }, { "fillText", "drawImage: 16x16 RGBA, 1x and 3x", 110, 214 },
    { "drawImageUrl", "file:///System/Library/CoreServices/DefaultDesktop.heic", 300, 190, 64, 48 },
    { "set", "font", "10px sans-serif" }, { "set", "fillStyle", "faint" }, { "fillText", "drawImage {url}: the picture at an address", 372, 214 },
}

local function own_class(data, state)
    -- The view runs once, so the backend's input feed is read in a computed that follows it.
    local last = ui.computed(function()
        local input = data.feed("gallery.input", {})
        if type(input) == "table" and input.last then return input.count .. " events; last: " .. input.last end
        return "no input yet"
    end)
    return klass("Wheel's own component", "Only where neither the library nor SwiftUI has one.", {
        { "Canvas", "Canvas", {
            { "ops: a display list with a camera (drag to pan, scroll to zoom, Fit + −) and hit regions that outline on hover and show their tip",
                put("Canvas", nil, { height = 220, bounds = { 0, 0, 400, 160 }, ops = CANVAS_SCENE, hits = {
                    { id = "a", rect = { 20, 20, 120, 44 }, tip = { "Node A", { { t = "ready", tone = "ok" }, { t = " · P1", tone = "muted" } } } },
                    { id = "b", rect = { 240, 96, 140, 44 }, tip = { "Node B: a long label cut to its box" } },
                    { id = "c", circle = { 200, 42, 14 }, tip = { { { t = "circle", mono = true, bold = true } } } },
                } }) },
            { "commands: a Canvas 2D command list a pane script records (paths, curves, arc, rect, roundRect, styles, globalAlpha, save/restore, translate, scale, rotate, fillText, drawImage); no camera, controls, background or border, `height` points tall, as wide as it is offered; reports its size as canvas-size:<canvasKey>; pointerAction raises {kind, x, y, button, modifiers, clicks (on down), dx, dy}",
                put("Canvas", nil, { commands = CANVAS_COMMANDS, height = 240, canvasKey = "gallery" }) },
            { "draw: ui.Canvas{key, height, draw = function(ctx, w, h), on_pointer = msg}; the script draws at the size the client reports and gets {kind = move|down|drag|up|wheel|magnify, x, y, button (0 left, 1 right, 2 middle), modifiers (command, shift, option, control held), clicks (on down), dx, dy} merged into msg, with magnification (the scale since the pinch began) and phase (began|changed|ended) on a magnify, and cancelled = true on an up whose press a second finger or the system took away; hover the box, click or tap to open it, drag or scroll to pan (two fingers on the phone), pinch to scale. On the phone a touch that starts on the Canvas never scrolls the page or changes pane",
                pointer_canvas(state.canvas, state.canvas_events) },
        } },
        { "Terminal", "Terminal", {
            { "pane: a terminal pane's id, height: points tall (default 320), as wide as it is offered; a pane script's host draws that pane's live terminal. Pane \"p1\" is not a terminal pane in most spaces, so the host shows its own note for it; a pane naming a live terminal pane draws it live",
                put("Terminal", nil, { pane = "p1", height = 120 }) },
        } },
        { "AgentChat", "AgentChat", {
            { "pane: an agent pane's id, height: points tall (default 320), as wide as it is offered. Pane \"p1\" is not an agent pane in most spaces, so the host shows its own note for it; a pane naming a live agent pane draws the agent's conversation and composer live",
                put("AgentChat", nil, { pane = "p1", height = 120 }) },
        } },
        { "WebView", "WebView", {
            { "url: an http or https address, height: points tall, as wide as it is offered; any other scheme shows a dashed note in place",
                put("WebView", nil, { url = "https://example.com", height = 220 }) },
            { "No height: the WebView takes the height the rest of the pane leaves, as a frame-less Table does, so controls above or below it stay put. Here a Column 220 points tall holds a line of text and a WebView with no height, which takes the rest",
                put("Column", {
                    txt("controls above the page", "caption"),
                    put("WebView", nil, { url = "https://example.com" }),
                }, { spacing = 4, modifiers = { { frame = { height = 220 } } } }) },
            { "artifact: an artifact's name, resolved in this space as `wheel artifact` does (project, then machine); its page as a web pane shows it, reloading when its files change. \"gallery-sample\" is no artifact in most spaces, so wheeld's refusal shows in place; a space with that artifact shows its page",
                put("WebView", nil, { artifact = "gallery-sample", height = 220 }) },
            { "height = \"content\" (artifact only): as tall as the page's document says it is (160 until it says), growing and shrinking with it; the page never scrolls inside it, so a scroll over it scrolls the pane. An embedded artifact's web view draws no background of its own: a page whose CSS sets none shows the pane under it",
                put("WebView", nil, { artifact = "gallery-sample", height = "content" }) },
            { "In a scrolling List, a WebView is cut to the List: scrolled past the List's top it hides under what is above the List, never over it",
                put("Column", {
                    txt("above the List", "caption"),
                    put("List", { txt("scroll down"), put("WebView", nil, { artifact = "gallery-sample", height = 220 }), txt("end") },
                        { spacing = 8, modifiers = { { frame = { height = 140 } } } }),
                }, { spacing = 4 }) },
            { "In a ZStack, the layers over a WebView draw over the page and take its clicks: here a Button floats at its top trailing corner",
                put("ZStack", {
                    put("WebView", nil, { artifact = "gallery-sample", height = "content" }),
                    put("Button", nil, { child = txt("Over the page"), action = { type = "noop" }, modifiers = { { padding = 8 } } }),
                }, { alignment = "topTrailing" }) },
        } },
        { "VideoStream", "VideoStream", {
            { "stream: <plugin>.<name>, a live H.264 or HEVC stream the plugin's backend serves (ADR-0053), height: points tall, as wide as it is offered, the picture fitted to it; with no height it fills the height the rest of the pane leaves, as a frame-less Table does (put it in a ZStack to float controls over it). input (default true): a click focuses it, and its keys, pointer and game controller events go to the backend; audio plays. The gallery's backend serves gallery.demo, a 320x180 test pattern at 30 fps with silent audio. The phone draws a note in its place",
                put("VideoStream", nil, { stream = "gallery.demo", height = 200 }) },
            { "fit = \"cover\": the picture fills the frame and what overflows is cropped, as Image's fit does; any other value fits the whole picture inside",
                put("VideoStream", nil, { stream = "gallery.demo", height = 120, fit = "cover" }) },
            { "volume: the audio's gain, 0 (silent) to 1 (default), as AVPlayer's volume; muted = true silences it and keeps volume",
                put("VideoStream", nil, { stream = "gallery.demo", height = 120, volume = 0.25 }) },
            { "input = false: the picture and sound only; nothing is sent",
                put("VideoStream", nil, { stream = "gallery.demo", height = 120, input = false }) },
            { "clipShape: the picture itself takes the rounded corners; after padding and a background it reads as a device's screen in its bezel",
                put("VideoStream", nil, { stream = "gallery.demo", height = 120, input = false,
                    modifiers = { { clipShape = { cornerRadius = 24 } }, { frame = { width = 213 } },
                        { padding = 8 }, { background = "black" }, { clipShape = { cornerRadius = 32 } } } }) },
            { "what the backend got: its gallery.input feed", secondary(last) },
        } },
    })
end

-- ───────────────────────────── the module ─────────────────────────────

local function is_state(v) return type(v) == "table" and v.get ~= nil end

local function init(previous)
    local s = previous or {}
    if not is_state(s.order) then s.order = ui.state({ "a", "b", "c" }) end
    if not is_state(s.count) then s.count = ui.state(0) end
    if not is_state(s.hovered) then s.hovered = ui.state(false) end
    -- The gesture row: where the drag box rests (x, y), how far the drag in progress has moved it (dx, dy) and its speed.
    if not is_state(s.drag) then s.drag = ui.state({ x = 0, y = 0, dx = 0, dy = 0, vx = 0, vy = 0 }) end
    if not is_state(s.gestures) then s.gestures = ui.state({ long = 0, rotation = 0, magnify = 1 }) end
    -- The focus row's binding: the box holding the keyboard, as the client reports it and as Focus Second sets it.
    if not is_state(s.focus) then s.focus = ui.state("none") end
    -- The key row: the last key its box took, and how often its shortcut Buttons were pressed.
    if not is_state(s.last_key) then s.last_key = ui.state("none") end
    if not is_state(s.bumps) then s.bumps = ui.state(0) end
    -- The tap row: how often each tap count fired, and where its SpatialTapGesture box was last tapped.
    if not is_state(s.taps) then s.taps = ui.state({ single = 0, double = 0 }) end
    if not is_state(s.tap_at) then s.tap_at = ui.state("none") end
    -- The onGeometryChange row's box: the size the client last reported.
    if not is_state(s.geometry) then s.geometry = ui.state({ width = 0, height = 0 }) end
    -- The Video row's bar: what the page asks of the player (playing, seek) and what it last reported (time, duration).
    if not is_state(s.video) then s.video = ui.state({ playing = false, seek = 0, time = 0, duration = 0, volume = 1, muted = false }) end
    if type(s.canvas) ~= "table" then s.canvas = { ox = 0, oy = 0, layout = { box = { x = POINTER_BOX.x, y = POINTER_BOX.y } } } end
    if not is_state(s.canvas_events) then s.canvas_events = ui.state(0) end
    return s
end

local function update(state, msg)
    if msg.type == "hovered" then
        state.hovered:set(msg.hovering == true)
    elseif msg.type == "focus" then
        if msg.focused then
            state.focus:set(msg.box)
        elseif state.focus:get() == msg.box then
            state.focus:set("none")
        end
    elseif msg.type == "want_focus" then
        state.focus:set(msg.box)
    elseif msg.type == "key" then
        local mods = table.concat(msg.modifiers or {}, "+")
        state.last_key:set(msg.key .. (if mods == "" then "" else " with " .. mods) .. " (" .. msg.phase .. ")")
    elseif msg.type == "exit" then
        state.last_key:set("exit command")
    elseif msg.type == "tapped" then
        local t = state.taps:get()
        state.taps:set({ single = t.single + (if msg.count == 1 then 1 else 0), double = t.double + (if msg.count == 2 then 1 else 0) })
    elseif msg.type == "spatial" then
        state.tap_at:set(string.format("%g, %g", msg.x, msg.y))
    elseif msg.type == "bump" then
        state.bumps:set(state.bumps:get() + 1)
    elseif msg.type == "video_playback" then
        local v = table.clone(state.video:get())
        v.time, v.duration, v.playing = msg.time, msg.duration, msg.playing
        state.video:set(v)
    elseif msg.type == "video_toggle" then
        local v = table.clone(state.video:get())
        v.playing = not v.playing
        state.video:set(v)
    elseif msg.type == "video_seek" then
        local v = table.clone(state.video:get())
        v.seek, v.time = msg.value, msg.value
        state.video:set(v)
    elseif msg.type == "video_volume" then
        local v = table.clone(state.video:get())
        v.volume, v.muted = msg.value, false
        state.video:set(v)
    elseif msg.type == "video_mute" then
        local v = table.clone(state.video:get())
        v.muted = not v.muted
        state.video:set(v)
    elseif msg.type == "geometry" then
        state.geometry:set({ width = msg.width, height = msg.height })
    elseif msg.type == "drag_changed" or msg.type == "drag_ended" then
        local d, t, v = state.drag:get(), msg.translation, msg.velocity
        if msg.type == "drag_changed" then
            state.drag:set({ x = d.x, y = d.y, dx = t.width, dy = t.height, vx = v.width, vy = v.height })
        else
            state.drag:set({ x = d.x + t.width, y = d.y + t.height, dx = 0, dy = 0, vx = v.width, vy = v.height })
        end
    elseif msg.type == "long_pressed" then
        local g = state.gestures:get()
        state.gestures:set({ long = g.long + 1, rotation = g.rotation, magnify = g.magnify })
    elseif msg.type == "rotated" then
        local g = state.gestures:get()
        state.gestures:set({ long = g.long, rotation = msg.rotation, magnify = g.magnify })
    elseif msg.type == "magnified" then
        local g = state.gestures:get()
        state.gestures:set({ long = g.long, rotation = g.rotation, magnify = msg.magnification })
    elseif msg.type == "reverse" then
        local flipped = {}
        local order = state.order:get()
        for i = #order, 1, -1 do table.insert(flipped, order[i]) end
        state.order:set(flipped)
    elseif msg.type == "inc" then
        state.count:set(state.count:get() + 1)
    elseif msg.type == "pointer" then
        pointer(state.canvas, msg)
        state.canvas_events:set(state.canvas_events:get() + 1)
    end
    return state
end

local function view(state, data)
    local page = col({
        txt("Component gallery", "h1"),
        secondary("A table per class of control: the basic components with every option, the SwiftUI controls, modifiers, then Wheel's own component."),
        secondary("Updated with every change to a component or modifier. This page sets 13 pt with a font modifier at its root, so it reads the same on the Mac and the phone; a page that sets no font reads in SwiftUI's body font."),
        content_class(data, state),
        controls_class(),
        inputs_class(),
        layout_class(),
        state_class(state),
        nav_class(),
        system_class(),
        table_class(),
        modifiers_class(state, data),
        own_class(data, state),
    }, { align = "start", modifiers = { { padding = 28 } } })
    return ui.Column{ align = "stretch", modifiers = { { font = { size = 13 } } }, page }
end

return { init = init, update = update, view = view }
