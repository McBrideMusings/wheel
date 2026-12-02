-- The message box: a text field, a Send button and one fixed-height line under them for the send's error.
local style = require("lib/style")

local M = {}

local ACTION = "wheel.agent.send"

local function trimmed(text)
    return (string.gsub(string.gsub(text or "", "^%s+", ""), "%s+$", ""))
end

local function is_state(v) return type(v) == "table" and v.get ~= nil end

-- The composer's ui.state values; one a reload carried over is kept.
function M.init(state)
    if not is_state(state.draft) then state.draft = ui.state("") end
    if not is_state(state.sending) then state.sending = ui.state(false) end
    if not is_state(state.error) then state.error = ui.state("") end
    if not is_state(state.unsent) then state.unsent = ui.state("") end
end

-- Handles the composer's messages; returns true when `msg` was one of them.
function M.update(state, msg)
    if msg.type == "draft" then
        state.draft:set(msg.value or "")
        return true
    elseif msg.type == "send" then
        local text = trimmed(state.draft:get())
        if text ~= "" and state.agent then
            wheel.action(ACTION, { agent = state.agent, text = text })
            state.sending:set(true)
            state.error:set("")
            state.unsent:set(text)
            state.draft:set("")
        end
        return true
    elseif msg.action == ACTION then
        state.sending:set(false)
        if msg.error then
            state.error:set(tostring(msg.error))
            -- give the person their text back to send again
            if trimmed(state.draft:get()) == "" then state.draft:set(state.unsent:get()) end
        else
            state.unsent:set("")
        end
        return true
    end
    return false
end

-- The composer row.
function M.view(state)
    local field = ui.TextField{
        label = "Message",
        value = state.draft,
        variant = "shortText",
        on_change = { type = "draft" },
        -- A filled, bordered box, so the field reads as something to tap on a dark page.
        modifiers = {
            { textFieldStyle = "plain" }, { padding = { vertical = 8, horizontal = 10 } }, { background = "controlBackground" },
            { clipShape = { cornerRadius = 8 } }, { overlay = { stroke = "separator", cornerRadius = 8 } },
            { frame = { minWidth = 120, maxWidth = "infinity" } },
        },
    }
    local send = ui.Button{
        child = ui.Text{ text = "Send", modifiers = { { frame = { minWidth = 48 } } } },
        action = { type = "send" },
    }
    return ui.Row{ spacing = 8, children = { field, send }, modifiers = { { padding = { 8, 10, 0, 10 } } } }
end

-- The line under the composer: always present, empty when there is nothing to say.
function M.note(state)
    local body = ui.computed(function()
        local err = state.error:get()
        if err ~= "" then return err end
        return if state.sending:get() then "Sending…" else ""
    end)
    local color = ui.computed(function() return if state.error:get() ~= "" then "red" else "secondary" end)
    local line = style.text(body, { size = 11, color = color, lines = 1 })
    table.insert(line.modifiers, { padding = { 0, 10 } })
    table.insert(line.modifiers, { frame = { height = 18 } })
    return line
end

return M
