-- The transcript as one List, a row per shown event, drawn by ui.each. Tool calls and their later updates are folded into
-- one card.
--
-- Each row's key comes from the event's `seq` (wheeld's number for it, which the fold's removals leave alone), so a new
-- feed value keeps every row whose key stays. A `user`, `text`, `thought` or `error` row binds its text, so a streamed
-- token, which replaces the last `text` event with a longer one, writes that one Text. A tool card or a plan is drawn
-- from its item once; its key also names what it draws from (the call's id and update count and whether it waits on a
-- permission, the plan's entries), so a change gives it a new key and swaps that one row.
local style = require("lib/style")
local tool_card = require("lib/tool_card")

local M = {}

local MAX_ROWS = 300 -- the last rows drawn
-- The JSON values the rows may hold: the runtime refuses a tree over 100,000, and the header, composer and note need
-- few. Rows are taken newest first until the next one would pass it.
local MAX_VALUES = 80000

-- The JSON values a node converts to, as the runtime counts them: every table and every scalar in it.
local function values(v)
    if type(v) ~= "table" then return 1 end
    local n = 1
    for _, x in pairs(v) do n += values(x) end
    return n
end

-- The events as shown items: each `tool_call` absorbs the `tool_update` events of its id and counts them in `updates`.
-- Kinds that are not drawn (turn_start, turn_end, mode, *_revised, retract, unknown) are dropped.
function M.fold(events)
    local items = {}
    local calls = {}
    for _, e in events or {} do
        local kind = e.kind
        if kind == "tool_call" then
            local call = {
                kind = "tool_call", seq = e.seq, id = e.id, title = e.title, tool_kind = e.tool_kind, status = e.status,
                content = e.content or {}, detail = e.detail, updates = 0,
            }
            calls[e.id] = call
            table.insert(items, call)
        elseif kind == "tool_update" then
            local call = calls[e.id]
            if call then
                if e.title then call.title = e.title end
                if e.status then call.status = e.status end
                if e.content then call.content = e.content end
                call.updates += 1
            end
        elseif kind == "user" or kind == "text" or kind == "thought" or kind == "plan" or kind == "error" then
            table.insert(items, e)
        end
    end
    return items
end

local PLAN_MARK = { completed = "☑", in_progress = "◐", pending = "☐" }

-- The text a `user`, `text`, `thought` or `error` row binds; nil for the kinds drawn whole.
local function body_of(item)
    local kind = item.kind
    if kind == "user" or kind == "text" or kind == "thought" then return item.text or "" end
    if kind == "error" then return item.message or "" end
    return nil
end

-- The row for `item`. `body` is its text, a string or a computed of it, for the kinds that bind one.
local function row(item, waiting, body)
    local kind = item.kind
    if kind == "user" then
        return style.box({ style.text("You", { size = 11, weight = "semibold", color = "secondary" }), style.text(body) })
    elseif kind == "text" then
        return style.text(body)
    elseif kind == "thought" then
        return style.box({
            style.text("Thinking", { size = 11, weight = "semibold", color = "secondary" }),
            style.text(body, { size = 12, color = "secondary" }),
        }, { fill = "background" })
    elseif kind == "error" then
        return style.text(body, { color = "red" })
    elseif kind == "tool_call" then
        return tool_card.view(item, waiting)
    elseif kind == "plan" then
        local kids = { style.text("Plan", { size = 11, weight = "semibold", color = "secondary" }) }
        for _, entry in item.entries or {} do
            table.insert(kids, style.text((PLAN_MARK[entry.status or ""] or "☐") .. " " .. (entry.content or ""), { size = 12 }))
        end
        return style.box(kids)
    else -- the empty transcript
        return style.text("Give this agent a task.", { color = "secondary" })
    end
end

-- The key of `item`'s row: what it binds stays under one key, and what it draws once is part of the key.
local function key_of(item, waiting)
    local kind = item.kind
    local key = kind .. tostring(item.seq)
    if kind == "tool_call" then
        return key .. "/" .. tostring(item.id) .. "/" .. item.updates .. (if waiting then "/w" else "")
    elseif kind == "plan" then
        local parts = {}
        for _, entry in item.entries or {} do table.insert(parts, (entry.status or "") .. ":" .. (entry.content or "")) end
        return key .. "/" .. table.concat(parts, "\n")
    end
    return key
end

-- `transcript`: a computed of the wheel.agent.transcript value; `requests`: a computed of the wheel.agent.requests value.
function M.view(transcript, requests)
    -- Each key's value count, kept for the keys of the last run only: a key draws the same structure for as long as it
    -- lasts (a bound text is one value whatever it says), so a row is counted once.
    local counted = {}
    local rows = ui.computed(function()
        local waiting = {}
        for _, r in (requests:get() or {}).requests or {} do
            if r.tool_call then waiting[r.tool_call] = true end
        end
        local items = M.fold((transcript:get() or {}).events)
        local newest, spent, seen = {}, 0, {}
        for i = #items, math.max(1, #items - MAX_ROWS + 1), -1 do
            local item = items[i]
            local wait = item.id ~= nil and waiting[item.id] == true
            local key = key_of(item, wait)
            local cost = counted[key] or values(row(item, wait, body_of(item)))
            seen[key] = cost
            spent += cost
            if spent > MAX_VALUES then break end
            table.insert(newest, { key = key, item = item, waiting = wait })
        end
        counted = seen
        local list = {}
        for i = #newest, 1, -1 do table.insert(list, newest[i]) end
        if #list == 0 then list[1] = { key = "empty", item = { kind = "empty" }, waiting = false } end
        return list
    end)
    return ui.List{
        spacing = 8,
        -- Padding, not a frame: a List with no frame fills the pane under the header and over the composer.
        modifiers = { { padding = { 4, 10 } } },
        scrollTo = ui.computed(function() return #rows:get() end),
        ui.each(rows, "key", function(r, _)
            local first = r:get()
            if body_of(first.item) == nil then return row(first.item, first.waiting) end
            return row(first.item, first.waiting, ui.computed(function() return body_of(r:get().item) end))
        end),
    }
end

return M
