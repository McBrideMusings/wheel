-- The generated rows of the `rows.list` feed in a Table, with a search field and a button that shows only the open
-- rows. Every value is a ui.state or a ui.computed, so the view runs once and an event writes only what read it.
local function init(previous)
    local s = previous or {}
    if s.query == nil then s.query = ui.state("") end
    if s.open_only == nil then s.open_only = ui.state(false) end
    return s
end

local function update(state, msg)
    if msg.type == "query" then
        state.query:set(msg.value or "")
    elseif msg.type == "open" then
        state.open_only:set(not state.open_only:get())
    end
end

local function view(state, data)
    local all = ui.computed(function()
        local feed = data.feed("rows.list", {}) or {}
        return feed.value or {}
    end)
    local shown = ui.computed(function()
        local q, open_only = string.lower(state.query:get()), state.open_only:get()
        local out = {}
        for _, r in all:get() do
            if (not open_only or r.state == "open") and (q == "" or string.find(string.lower(r.title), q, 1, true)) then
                table.insert(out, r)
            end
        end
        return out
    end)
    local open_count = ui.computed(function()
        local n = 0
        for _, r in all:get() do
            if r.state == "open" then n += 1 end
        end
        return tostring(n)
    end)
    local sections = ui.computed(function()
        local rows = {}
        for _, r in shown:get() do
            table.insert(rows, { id = r.id, cells = {
                { key = "id", text = r.id, mono = true },
                { key = "title", text = r.title },
                { key = "state", text = r.state },
            } })
        end
        return { { id = "rows", rows = rows } }
    end)
    return ui.Column{
        align = "stretch",
        ui.Row{
            ui.TextField{ label = "Search", value = "", on_change = { type = "query" }, modifiers = { { frame = { maxWidth = "infinity" } } } },
            -- A status box: a Button whose first Text is its count. It toggles the open-only filter.
            ui.Button{ child = ui.Text{ text = open_count }, action = { type = "open" } },
        },
        ui.Table{
            columns = { { key = "id", label = "Id", width = 90 }, { key = "title", label = "Title" }, { key = "state", label = "State", width = 70 } },
            sections = sections,
        },
    }
end

return { init = init, update = update, view = view }
