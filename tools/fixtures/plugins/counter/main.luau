-- The counter fixture: a pane with no backend that keeps its number in wheeld's store, under
-- the key `count` in this pane's own scope, so it reads the same number after the client restarts.
local shown = 0

local function update(state, msg)
    if msg.type == "add" then
        wheel.action("wheel.store.put", { key = "count", value = shown + msg.by })
    elseif msg.type == "reset" then
        wheel.action("wheel.store.delete", { key = "count" })
    end
end

local function view(state, data)
    local entry, stale = data.feed("wheel.store", { key = "count" })
    shown = if entry then entry.value else 0
    return ui.Column{
        spacing = 12,
        modifiers = { { padding = 16 } },
        ui.Text{ text = tostring(shown) .. (if stale then " (stale)" else ""), modifiers = { { font = { size = 34, weight = "bold" } } } },
        ui.Row{
            spacing = 8,
            ui.Button{ child = ui.Text("-1"), action = { type = "add", by = -1 } },
            ui.Button{ child = ui.Text("+1"), action = { type = "add", by = 1 } },
            ui.Button{ child = ui.Text("Reset"), action = { type = "reset" } },
        },
    }
end

return { init = function(previous) return previous or {} end, update = update, view = view }
