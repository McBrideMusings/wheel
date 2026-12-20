-- The line under an agent's composer (ADR-0035): the items `chat.footer.items` lists, left to right, each an icon and its
-- text. `wheel.agent.footer` is `{ agent, items, logins, provider, home_dir, login, account }` for the agent pane the
-- footer sits under. The pane's address is `footer:<agent pane>/<plugin>/<pane>`. `context` is the composer row's ring,
-- not drawn here. Items that do not fit the width give way from the end, whole, and a `…` stands for them.
local CHAR_W, ICON_W, GAP, MORE_W = 6.2, 16, 10, 14
local SIZE = 12

local ICONS = {
    background = "gearshape.2",
    directory = "folder",
    branch = "arrow.triangle.branch",
    profile = "person.crop.circle",
    billing = "creditcard",
}

-- The home folder written as `~`.
local function with_tilde(path, home)
    if home ~= nil and home ~= "" and string.sub(path, 1, #home) == home then
        return "~" .. string.sub(path, #home + 1)
    end
    return path
end

-- `1 shell · 2 agents`; nil when none run.
local function background_text(agent)
    local parts = {}
    local function add(n, one, many)
        if n > 0 then table.insert(parts, if n == 1 then "1 " .. one else n .. " " .. many) end
    end
    add(agent.shells or 0, "shell", "shells")
    add(agent.agents or 0, "agent", "agents")
    if #parts == 0 then return nil end
    return table.concat(parts, " · ")
end

-- The entry for footer item `id`, or nil when it has nothing to show: { key, icon, text, help, action }.
local function entry(id, v)
    local agent = v.agent
    if id == "background" then
        local text = background_text(agent)
        if text == nil then return nil end
        return { key = id, icon = ICONS[id], text = text, help = "Background tasks the agent has running" }
    elseif id == "directory" then
        local text = with_tilde(agent.directory, v.home_dir)
        return { key = id, icon = ICONS[id], text = text, help = "Show " .. text .. " in Finder",
            action = { reveal = { url = "file://" .. agent.directory } } }
    elseif id == "branch" then
        if agent.branch == nil then return nil end
        return { key = id, icon = ICONS[id], text = agent.branch, help = "Copy the branch name",
            action = { copy = { text = agent.branch } } }
    elseif id == "changes" then
        local added, removed = agent.added or 0, agent.removed or 0
        if agent.branch == nil or added + removed == 0 then return nil end
        return { key = id, text = "+" .. added .. " −" .. removed, help = "Lines added and removed against HEAD, untracked files not counted" }
    elseif id == "profile" then
        if v.account == nil or (v.logins or 0) < 2 then return nil end
        return { key = id, icon = ICONS[id], text = v.account.name, help = "The " .. agent.harness .. " login this pane runs under" }
    elseif id == "billing" then
        local text = if agent.harness == "pi" then v.provider else (v.login and v.login.billing)
        if text == nil or text == "" then return nil end
        return { key = id, icon = ICONS[id], text = text, help = if agent.harness == "pi" then "The provider of the model pi runs" else "What pays for this login, from its usage reading" }
    end
    return nil
end

local function width_of(e)
    return #e.text * CHAR_W + (if e.icon ~= nil then ICON_W else 0)
end

local function item_view(e)
    local kids = {}
    if e.icon ~= nil then
        table.insert(kids, ui.Icon{ name = e.icon, modifiers = { { font = { size = SIZE } }, { foregroundStyle = "secondary" } } })
    end
    table.insert(kids, ui.Text{ text = e.text, modifiers = { { font = { size = SIZE } }, { foregroundStyle = "secondary" } } })
    local row = ui.Row{ spacing = 4, children = kids }
    -- A fixed width keeps each item the size of its text, never a share of the row.
    local frame = { frame = { width = width_of(e), alignment = "leading" } }
    if e.action == nil then
        return ui.Row{ spacing = 0, modifiers = { frame, { help = e.help } }, children = { row } }
    end
    return ui.Button{ variant = "borderless", action = e.action, modifiers = { frame, { help = e.help } }, child = row }
end

local function init(previous)
    local state = previous or {}
    if state.width == nil then state.width = ui.state(0) end
    return state
end

local function update(state, msg)
    if msg.type == "geometry" then state.width:set(msg.width) end
end

local function view(state, data)
    -- `footer:<agent pane>/<plugin>/<pane>`: the agent pane is the first part.
    local pane = string.match(data.pane, "^footer:([^/]+)/")
    local last = nil
    local value = ui.computed(function()
        local v = data.feed("wheel.agent.footer", { agent = pane })
        if v ~= nil then last = v end
        return last
    end)
    local rows = ui.computed(function()
        local v = value:get()
        if v == nil or v.agent == nil then return {} end
        local all = {}
        for _, id in ipairs(v.items or {}) do
            local e = entry(id, v)
            if e ~= nil then table.insert(all, e) end
        end
        local room = state.width:get()
        if room <= 0 then
            for _, e in ipairs(all) do e.key = e.key .. ":" .. e.text end
            return all
        end
        local out, used = {}, 0
        for i, e in ipairs(all) do
            local need = width_of(e) + (if i > 1 then GAP else 0)
            local more = if i < #all then GAP + MORE_W else 0
            if used + need + more > room then
                table.insert(out, { key = "more", text = "…", help = "More items don't fit in this width" })
                break
            end
            used += need
            e.key = e.key .. ":" .. e.text
            table.insert(out, e)
        end
        return out
    end)
    return ui.Row{
        spacing = GAP,
        modifiers = { { frame = { maxWidth = "infinity", alignment = "leading" } }, { onGeometryChange = { type = "geometry" } } },
        children = { ui.each(rows, "key", function(r, _) return item_view(r:get()) end) },
    }
end

return { init = init, update = update, view = view }
