-- The agent view: one agent pane's conversation as a Luau pane. `wheel.agent.transcript`, `.status` and `.requests` are
-- the agent's feeds; `wheel.agent.send` is its composer. The permission prompt is the host's card under this pane.
--
-- The view binds ui.state and ui.computed, so it runs once: a feed's new value re-runs only the computeds that read it,
-- and each writes the node properties it holds (docs/plugin-runtime.md, Bound state).
local status_header = require("lib/status_header")
local transcript = require("lib/transcript")
local composer = require("lib/composer")

local function init(previous)
    local state = previous or {}
    composer.init(state)
    return state
end

local function update(state, msg)
    composer.update(state, msg)
    return state
end

-- A computed of feed `name`'s value, the last one it had while a new params set reads nil before the feed answers.
-- With `stale`, it is `{ value, stale }` instead.
local function feed(data, name, params, stale)
    local last = nil
    return ui.computed(function()
        local value, is_stale = data.feed(name, params)
        if value ~= nil then last = value end
        if stale then return { value = last, stale = is_stale == true } end
        return last
    end)
end

local function view(state, data)
    local pane = data.pane
    state.agent = pane
    local params = { agent = pane }
    local status = feed(data, "wheel.agent.status", params, true)
    local events = feed(data, "wheel.agent.transcript", params)
    local requests = feed(data, "wheel.agent.requests", params)
    -- 13 pt, the Mac's body size, on every platform, so the pane reads the same on a phone.
    return ui.Column{
        spacing = 0,
        modifiers = { { font = { size = 13 } } },
        children = {
            status_header.view(pane, status),
            transcript.view(events, requests),
            composer.view(state),
            composer.note(state),
        },
    }
end

return { init = init, update = update, view = view }
