-- The one fixed-height row at the top: the agent pane, its phase, the queued count and whether the feed is stale.
local style = require("lib/style")

local M = {}

local HEIGHT = 28

-- `status`: a computed of `{ value = the wheel.agent.status value (nil before it is read), stale }`. Each text and colour
-- is its own computed, so a status change writes only the properties that differ.
function M.view(pane, status)
    local function st() return (status:get().value or {}).state or {} end
    local phase = ui.computed(function() return st().phase or "…" end)
    local stale = ui.computed(function() return status:get().stale end)
    local right = ui.computed(function()
        local queued = st().queued or 0
        local is_stale = stale:get()
        return (if queued > 0 then queued .. " queued" else "")
            .. (if is_stale then (if queued > 0 then "  " else "") .. "stale" else "")
    end)
    return ui.Row{
        spacing = 8,
        children = {
            style.text(pane or "", { size = 13, weight = "semibold" }),
            ui.Text{
                text = phase,
                modifiers = {
                    { font = { size = 12, weight = "regular", design = "default" } },
                    { foregroundStyle = ui.computed(function() return if phase:get() == "busy" then "orange" else "secondary" end) },
                    { frame = { minWidth = 56, alignment = "leading" } },
                },
            },
            ui.Text{
                text = right,
                modifiers = {
                    { font = { size = 12, weight = "regular", design = "default" } },
                    { foregroundStyle = ui.computed(function() return if stale:get() then "red" else "secondary" end) },
                    { frame = { minWidth = 96, alignment = "trailing" } },
                },
            },
        },
        modifiers = { { padding = { 0, 10 } }, { frame = { height = HEIGHT, maxWidth = "infinity", alignment = "leading" } } },
    }
end

return M
