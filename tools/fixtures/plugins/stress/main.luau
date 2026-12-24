-- One heavy version of every component a pane can name, for perf-components.sh: a TextField names
-- the component, and a press of the Button changes its data. A component added to the client gets
-- an entry here, or the check fails.
local MANY, LAZY = 500, 10000
local PICTURE = "file:///System/Library/CoreServices/Dock.app/Contents/Resources/url@2x.png"

local function act() return { type = "act" } end

local function many(n, make)
    local out = {}
    for i = 1, n do out[i] = make(i) end
    return out
end

local function put(component, children, props)
    local node = props or {}
    if children then
        for i, c in children do node[i] = c end
    end
    return ui[component](node)
end

-- `n` of one control, each showing the tick so every press changes all of them.
local function column(n, make)
    return put("Column", many(n, make))
end

local function label(i, tick) return `row {i} of tick {tick}` end

local function text(i, tick) return ui.Text{ text = label(i, tick) } end

local function options(tick)
    return { { label = `All {tick}`, value = "a" }, { label = "Open", value = "b" }, { label = "Closed", value = "c" } }
end

local function points(tick)
    return many(1000, function(i) return { x = `{i}`, y = (i * 7 + tick * 13) % 101, series = "a" } end)
end

-- Twelve waveforms of 600 bars, one path each: an audio player's page.
local function waveforms(tick)
    return column(12, function(c)
        return ui.Canvas{
            key = `wave{c}`, height = 40,
            draw = function(ctx, w)
                ctx.fillStyle = "accent"
                ctx:beginPath()
                for i = 0, 599 do
                    local h = 2 + ((i * 37 + c * 11 + tick * 5) % 36)
                    ctx:rect(i * w / 600, (40 - h) / 2, math.max(w / 600 - 0.5, 0.5), h)
                end
                ctx:fill()
            end,
        }
    end)
end

local function table_rows(tick)
    return ui.Table{
        columns = { { key = "id", label = "Id", width = 90 }, { key = "title", label = "Title" } },
        sections = { { title = "", rows = many(LAZY, function(i)
            return { id = `r{i}`, cells = { { key = "id", text = `{i}` }, { key = "title", text = label(i, tick) } } }
        end) } },
    }
end

local heavy = {
    Alert = function(t) return ui.Alert{ title = `Delete {t}?`, message = string.rep("This cannot be undone. ", 200), presented = true, buttons = { { title = "Cancel", role = "cancel", action = act() } } } end,
    Button = function(t) return column(MANY, function(i) return ui.Button{ child = text(i, t), action = act() } end) end,
    Canvas = waveforms,
    Card = function(t) return column(MANY, function(i) return ui.Card{ child = text(i, t) } end) end,
    Chart = function(t) return ui.Chart{ mark = "bar", data = { values = points(t) }, encoding = { x = { field = "x" }, y = { field = "y", type = "quantitative" } } } end,
    CheckBox = function(t) return column(MANY, function(i) return ui.CheckBox{ label = label(i, t), value = i % 2 == 0 } end) end,
    ChoicePicker = function(t) return column(200, function(i) return ui.ChoicePicker{ label = `{i}`, options = options(t), value = { "a" }, variant = "mutuallyExclusive" } end) end,
    ColorPicker = function(t) return column(MANY, function(i) return ui.ColorPicker{ title = label(i, t), value = "#3478F6" } end) end,
    Column = function(t) return column(MANY * 4, function(i) return text(i, t) end) end,
    ConfirmationDialog = function(t) return ui.ConfirmationDialog{ title = `Discard {t}?`, presented = true, buttons = many(30, function(i) return { title = label(i, t), action = act() } end) } end,
    DateTimeInput = function(t) return column(200, function(i) return ui.DateTimeInput{ label = label(i, t), value = "2026-11-06T14:30:00", enableDate = true, enableTime = true } end) end,
    Divider = function(t) return column(MANY, function(i) return put("Column", { text(i, t), ui.Divider{} }) end) end,
    Form = function(t) return put("Form", many(50, function(s) return put("Section", many(10, function(i) return text(i, t) end), { title = `{s}` }) end), { style = "grouped" }) end,
    Gauge = function(t) return column(MANY, function(i) return ui.Gauge{ title = label(i, t), value = (i + t) % 100, min = 0, max = 100 } end) end,
    Grid = function(t) return put("Grid", many(MANY, function(i) return put("GridRow", { text(i, t), text(i, t), text(i, t) }) end)) end,
    HSplitView = function(t) return put("HSplitView", { column(MANY, function(i) return text(i, t) end), column(MANY, function(i) return text(i, t) end) }) end,
    Icon = function(t) return column(MANY, function(i) return put("Row", { ui.Icon{ name = if (i + t) % 2 == 0 then "star" else "trash" }, text(i, t) }) end) end,
    Image = function(t) return column(MANY, function(i) return put("Row", { ui.Image{ url = PICTURE, modifiers = { { resizable = true }, { scaledToFit = true }, { frame = { maxWidth = 24 } } } }, text(i, t) }) end) end,
    LabeledContent = function(t) return column(MANY, function(i) return ui.LabeledContent{ title = `{i}`, value = label(i, t) } end) end,
    LazyVGrid = function(t) return put("LazyVGrid", many(MANY * 2, function(i) return text(i, t) end), { columns = { { flexible = {} }, { flexible = {} }, { flexible = {} } } }) end,
    Link = function(t) return column(MANY, function(i) return ui.Link{ title = label(i, t), destination = "https://apple.com" } end) end,
    List = function(t) return put("List", many(LAZY, function(i) return ui.Text{ key = `{i}`, text = label(i, t) } end)) end,
    Menu = function(t) return column(MANY, function(i) return put("Menu", { ui.Button{ child = ui.Text("Copy"), action = act() } }, { title = label(i, t) }) end) end,
    Modal = function(t) return ui.Modal{ title = `Details {t}`, presented = true, trigger = ui.Button{ child = ui.Text("Open"), action = act() }, child = column(MANY, function(i) return text(i, t) end) } end,
    NavigationSplitView = function(t) return put("NavigationSplitView", { put("List", many(LAZY, function(i) return ui.Text{ key = `{i}`, text = label(i, t) } end)), column(MANY, function(i) return text(i, t) end) }) end,
    NavigationStack = function(t) return put("NavigationStack", { column(MANY, function(i) return text(i, t) end) }, { title = `Stack {t}` }) end,
    PasteButton = function(t) return column(MANY, function(i) return put("Row", { ui.PasteButton{ action = act() }, text(i, t) }) end) end,
    ProgressView = function(t) return column(MANY, function(i) return ui.ProgressView{ title = label(i, t), value = ((i + t) % 100) / 100, total = 1 } end) end,
    Row = function(t) return column(100, function(r) return put("Row", many(20, function(i) return text(i, t) end)) end) end,
    Section = function(t) return put("List", many(100, function(s) return put("Section", many(100, function(i) return ui.Text{ key = `{s}.{i}`, text = label(i, t) } end), { title = `{s}` }) end)) end,
    ShareLink = function(t) return column(MANY, function(i) return ui.ShareLink{ item = "https://apple.com", title = label(i, t) } end) end,
    Slider = function(t) return column(MANY, function(i) return ui.Slider{ key = `{i}`, min = 0, max = 100, value = (i + t) % 100 } end) end,
    Spacer = function(t) return column(MANY, function(i) return put("Row", { text(i, t), ui.Spacer{}, text(i, t) }) end) end,
    Stepper = function(t) return column(MANY, function(i) return ui.Stepper{ title = label(i, t), value = i % 10, min = 0, max = 10 } end) end,
    Table = table_rows,
    Tabs = function(t) return ui.Tabs{ tabs = many(30, function(i) return { title = `T{i}`, child = column(MANY, function(j) return text(j, t) end) } end) } end,
    Text = function(t) return column(200, function(i) return ui.Text{ text = string.rep(label(i, t) .. " ", 20) } end) end,
    TextField = function(t) return column(200, function(i) return ui.TextField{ label = label(i, t), value = "" } end) end,
    Toolbar = function(t) return put("Toolbar", { column(MANY, function(i) return text(i, t) end), ui.Button{ child = ui.Text(`Item {t}`), action = act() } }) end,
    VSplitView = function(t) return put("VSplitView", { column(MANY, function(i) return text(i, t) end), column(MANY, function(i) return text(i, t) end) }) end,
    ViewThatFits = function(t) return column(MANY, function(i) return put("ViewThatFits", { put("Row", { text(i, t), text(i, t) }), text(i, t) }, { ["in"] = "horizontal" }) end) end,
    ZStack = function(t) return column(MANY, function(i) return put("ZStack", { text(i, t), ui.Text(`{t}`) }) end) end,
}
heavy.GridRow = heavy.Grid

local function init(previous)
    return previous or { component = "", tick = 0 }
end

local function update(state, msg)
    if msg.type == "component" then
        state.component = msg.value or ""
    elseif msg.type == "tick" then
        state.tick += 1
    end
end

local function view(state)
    local make = heavy[state.component]
    return put("Column", {
        put("Row", {
            ui.TextField{ label = "Component", value = "", on_change = { type = "component" } },
            ui.Button{ child = ui.Text("Tick"), action = { type = "tick" } },
        }),
        make and make(state.tick) or ui.Text("no component"),
    })
end

return { init = init, update = update, view = view }
