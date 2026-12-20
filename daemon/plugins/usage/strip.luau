-- The window's bottom row, right of the connection marks: the machine whose logins these are, `usage ↻ age`, then one
-- entry per login (ADR-0034): its name
-- over its plan, then up to two metered windows as lines of label, bar, percentage, pace and time to reset.
-- `wheel.usage` is `{ machine, board, reading, now }`: the machine's name, the usage board, whether a forced read runs, and the minute's unix
-- time, since a script has no clock. Whole logins that do not fit the row's width give way to `+N`.
local CHAR_W, GAP = 5.6, 4
local BAR_W, BAR_H, PCT_W, PACE_W, LINES = 36, 4, 30, 26, 2
local TRACK = "#2c3d34"
local DIVIDER_W = 11
-- What an entry takes beyond its text: its frame's 4 pt and the row's 4 pt spacing.
local SLACK = 8

-- Seconds since the Unix epoch of an RFC 3339 time; nil when absent or unreadable.
local function epoch(iso)
    if iso == nil then return nil end
    local y, mo, d, h, mi, s = string.match(iso, "^(%d+)-(%d+)-(%d+)T(%d+):(%d+):(%d+)")
    if y == nil then return nil end
    y, mo, d = tonumber(y), tonumber(mo), tonumber(d)
    if mo <= 2 then y -= 1 end
    local era = math.floor(y / 400)
    local yoe = y - era * 400
    local doy = math.floor((153 * ((mo + 9) % 12) + 2) / 5) + d - 1
    local doe = yoe * 365 + math.floor(yoe / 4) - math.floor(yoe / 100) + doy
    local t = (era * 146097 + doe - 719468) * 86400 + tonumber(h) * 3600 + tonumber(mi) * 60 + tonumber(s)
    local sign, oh, om = string.match(iso, "([%+%-])(%d%d):(%d%d)$")
    if sign ~= nil then
        local off = tonumber(oh) * 3600 + tonumber(om) * 60
        t = t - (if sign == "+" then off else -off)
    end
    return t
end

-- "0s", "14m", "3h", "2d".
local function age_short(secs)
    if secs < 60 then return secs .. "s" end
    if secs < 3600 then return math.floor(secs / 60) .. "m" end
    if secs < 86400 then return math.floor(secs / 3600) .. "h" end
    return math.floor(secs / 86400) .. "d"
end

local function fill_of(pct, stale)
    if stale then return TRACK end
    if pct >= 95 then return "#ff453a" end
    if pct >= 80 then return "#ff9f0a" end
    return "#9fb3a9"
end

-- Time to reset as two units at most, no spaces: "31m", "5h12m", "2d9h"; "now" once it has passed; "" when unknown.
local function countdown(iso, now)
    local at = epoch(iso)
    if at == nil then return "" end
    local secs = at - now
    if secs <= 0 then return "now" end
    if secs < 3600 then return math.max(math.floor(secs / 60), 1) .. "m" end
    if secs < 86400 then return math.floor(secs / 3600) .. "h" .. math.floor(secs % 3600 / 60) .. "m" end
    return math.floor(secs / 86400) .. "d" .. math.floor(secs % 86400 / 3600) .. "h"
end

-- The share of a window that has gone by, 0 to 1; nil without a reset time and a length.
local function elapsed(win, now)
    local at = epoch(win.resets_at)
    if at == nil or win.length_secs == nil or win.length_secs <= 0 then return nil end
    return math.clamp(1 - (at - now) / win.length_secs, 0, 1)
end

-- The windows of `account` that `usage.meters` draws, in meter order.
local function windows_of(board, agent, account)
    local reading = account.usage.reading
    local out = {}
    if reading == nil then return out end
    for _, m in ipairs(board.meters or {}) do
        if m.agent == agent.id then
            for _, w in ipairs(reading.windows or {}) do
                if w.id == m.window then table.insert(out, w) end
            end
        end
    end
    return out
end

-- A login's name column: the folder (else the agent's name) over the billing and email labels `usage.labels` names.
local function names_of(board, agent, account)
    local folder = nil
    local rest = {}
    local reading = account.usage.reading
    for _, label in ipairs(board.labels or {}) do
        if label == "folder" and #agent.accounts >= 2 then
            folder = account.name
        elseif label == "billing" and reading ~= nil and reading.billing ~= nil then
            table.insert(rest, reading.billing)
        elseif label == "email" and reading ~= nil and reading.email ~= nil then
            table.insert(rest, reading.email)
        end
    end
    return folder or agent.name, if #rest > 0 then table.concat(rest, " · ") else nil
end

-- The entries of the strip in order, each with the width it takes: a note (why an agent has no login), or a login.
local function entries(value)
    local out = {}
    if value == nil or value.board == nil then return out end
    local board, now = value.board, value.now or 0
    for _, agent in ipairs(board.agents or {}) do
        if agent.shown then
            if #(agent.accounts or {}) == 0 then
                local text = agent.name .. ": " .. (agent.why or "no reading")
                table.insert(out, { key = "note-" .. agent.id, top = text, note = true, rows = {}, names_w = #text * CHAR_W, width = #text * CHAR_W })
            end
            for _, account in ipairs(agent.accounts or {}) do
                local top, bottom = names_of(board, agent, account)
                local names_w = math.max(#top, bottom and #bottom or 0) * CHAR_W
                local entry = { key = agent.id .. "-" .. account.id, top = top, bottom = bottom, rows = {}, names_w = names_w, width = names_w }
                local reading = account.usage.reading
                if reading == nil then
                    entry.warn = string.match(account.usage.why or "", "^[^:]*") .. " · sign in"
                    entry.width += GAP * 2 + #entry.warn * CHAR_W
                else
                    local stale = account.usage.kind == "stale"
                    local wins = windows_of(board, agent, account)
                    local label_w, wide = 0, 0
                    for i = 1, math.min(#wins, LINES) do label_w = math.max(label_w, #wins[i].id * CHAR_W) end
                    for i = 1, math.min(#wins, LINES) do
                        local w = wins[i]
                        local share = elapsed(w, now)
                        local points = if share ~= nil then math.floor(w.pct - share * 100 + 0.5) else nil
                        local pace, hot = "–", false
                        if points ~= nil and not stale then
                            hot = points > 0
                            pace = if points > 0 then "+" .. points elseif points < 0 then "−" .. -points else "0"
                        end
                        local cd = countdown(w.resets_at, now)
                        table.insert(entry.rows, {
                            id = w.id, label = w.id, label_w = label_w,
                            pct = (if stale then "~" else "") .. math.floor(w.pct + 0.5) .. "%",
                            fill = math.max(math.clamp(w.pct, 0, 100) / 100 * BAR_W, BAR_H), color = fill_of(w.pct, stale),
                            tick = if share ~= nil and not stale then share * (BAR_W - 1) else nil,
                            pace = pace, hot = hot, cd = cd,
                        })
                        wide = math.max(wide, label_w + GAP + BAR_W + GAP + PCT_W + GAP + PACE_W + GAP + #cd * CHAR_W)
                    end
                    entry.win_w = wide
                    entry.width += 8 + wide
                end
                table.insert(out, entry)
            end
        end
    end
    return out
end

-- The oldest reading's age in seconds, as of the feed's minute.
local function oldest(value)
    local worst = 0
    if value == nil or value.board == nil then return 0 end
    for _, agent in ipairs(value.board.agents or {}) do
        for _, account in ipairs(agent.accounts or {}) do
            local r = account.usage.reading
            if agent.shown and r ~= nil then worst = math.max(worst, (value.now or 0) - math.floor(r.read_at / 1000)) end
        end
    end
    return math.max(worst, 0)
end

local function stale_any(value)
    if value == nil or value.board == nil then return false end
    for _, agent in ipairs(value.board.agents or {}) do
        for _, account in ipairs(agent.accounts or {}) do
            if agent.shown and account.usage.kind ~= "fresh" then return true end
        end
    end
    return false
end

local function bar(l)
    local ops = {
        { op = "rect", r = { { 0, 0, BAR_W, BAR_H } }, fill = TRACK, radius = 2 },
        { op = "rect", r = { { 0, 0, l.fill, BAR_H } }, fill = l.color, radius = 2 },
    }
    if l.tick ~= nil then table.insert(ops, { op = "rect", r = { { l.tick, -2, 1, BAR_H + 4 } }, fill = "#ffffff" }) end
    return ui.Canvas{ bounds = { 0, -2, BAR_W, BAR_H + 4 }, ops = ops, modifiers = { { frame = { width = BAR_W, height = BAR_H + 4 } } } }
end

local function text(t, size, style, width, align)
    local mods = { { font = { size = size } }, { foregroundStyle = style } }
    if width ~= nil then table.insert(mods, { frame = { width = width, alignment = align } }) end
    return ui.Text{ text = t, modifiers = mods }
end

local function line(l)
    return ui.Row{ spacing = GAP, modifiers = { { frame = { height = 12 } } }, children = {
        text(l.label, 11, "secondary", l.label_w, "leading"),
        bar(l),
        text(l.pct, 11, "primary", PCT_W, "trailing"),
        text(l.pace, 11, if l.hot then "orange" else "secondary", PACE_W, "trailing"),
        text(l.cd, 11, "secondary"),
    } }
end

local function divider()
    return ui.Divider{ axis = "vertical", modifiers = { { frame = { width = 1, height = 20 } }, { padding = { 0, 5 } } } }
end

local function entry_view(e)
    if e.more then return text(e.top, 11, "secondary") end
    local names = { text(e.top, 11, if e.note then "secondary" else "primary") }
    if e.bottom ~= nil then table.insert(names, text(e.bottom, 10, "secondary")) end
    local kids = {}
    if e.divider then table.insert(kids, divider()) end
    table.insert(kids, ui.Column{ spacing = 0, align = "start", modifiers = { { frame = { width = e.names_w, alignment = "leading" } } }, children = names })
    if e.warn ~= nil then
        table.insert(kids, text(e.warn, 11, "orange"))
    elseif #e.rows > 0 then
        local lines = {}
        for _, l in ipairs(e.rows) do table.insert(lines, line(l)) end
        table.insert(kids, ui.Column{ spacing = 0, align = "start", modifiers = { { frame = { width = e.win_w, alignment = "leading" } } }, children = lines })
    end
    return ui.Row{ spacing = 8, children = kids, modifiers = { { frame = { width = e.width + (if e.divider then DIVIDER_W + 8 else 0) + 4, alignment = "leading" } } } }
end

local function init(previous)
    local state = previous or {}
    if state.width == nil then state.width = ui.state(0) end
    return state
end

local function update(state, msg)
    if msg.type == "geometry" then
        state.width:set(msg.width)
    elseif msg.type == "refresh" then
        wheel.action("wheel.usage.refresh", {})
    end
end

local function view(state, data)
    local last = nil
    local value = ui.computed(function()
        local v = data.feed("wheel.usage", {})
        if v ~= nil then last = v end
        return last
    end)
    local machine = ui.computed(function() local v = value:get(); return v ~= nil and v.machine or "" end)
    -- The entries that fit beside the machine's name and the `usage ↻ age` group, then `+N` for the rest.
    local rows = ui.computed(function()
        local all = entries(value:get())
        local room = state.width:get() - 118 - #machine:get() * CHAR_W - 10
        local out, used = {}, 0
        for i, e in ipairs(all) do
            local left = #all - i
            local more = if left > 0 then 30 else 0
            if used + e.width + SLACK + more > room and i > 1 and state.width:get() > 0 then
                table.insert(out, { key = "more", top = "+" .. (#all - i + 1), more = true })
                break
            end
            e.divider = i > 1
            used += e.width + SLACK + (if e.divider then DIVIDER_W + 8 else 0)
            e.key = e.key .. ":" .. e.top .. ":" .. e.width .. ":" .. tostring(e.divider)
            table.insert(out, e)
        end
        return out
    end)
    local reading = ui.computed(function() local v = value:get(); return v ~= nil and v.reading == true end)
    local age = ui.computed(function()
        if reading:get() then return "reading…" end
        local v = value:get()
        local text = age_short(oldest(v))
        return if stale_any(v) then text .. " old" else text
    end)
    return ui.Row{
        spacing = 4,
        modifiers = { { frame = { maxWidth = "infinity", height = 28, alignment = "leading" } }, { onGeometryChange = { type = "geometry" } } },
        children = {
            ui.Text{ text = machine, modifiers = { { font = { size = 11 } }, { foregroundStyle = "primary" }, { padding = { 0, 3 } } } },
            ui.Button{
                variant = "borderless",
                action = { type = "refresh" },
                modifiers = { { frame = { width = 112, alignment = "leading" } } },
                child = ui.Row{ spacing = 4, children = {
                    ui.Text{ text = "usage", modifiers = { { font = { size = 11 } }, { foregroundStyle = "secondary" } } },
                    ui.Icon{ name = ui.computed(function() return if reading:get() then "arrow.triangle.2.circlepath" else "arrow.clockwise" end), modifiers = { { font = { size = 11 } }, { foregroundStyle = "secondary" } } },
                    ui.Text{ text = age, modifiers = { { font = { size = 11 } }, { foregroundStyle = ui.computed(function() return if stale_any(value:get()) then "orange" else "secondary" end) } } },
                } },
            },
            ui.each(rows, "key", function(r, _) return entry_view(r:get()) end),
        },
    }
end

return { init = init, update = update, view = view }
