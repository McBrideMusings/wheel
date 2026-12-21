-- The line under an agent's composer, laid out like a Claude Code status line: the directory, the branch (or its open
-- pull request), the lines changed, the papercuts logged and the login. `wheel.agent.footer` gives the agent's
-- directory, branch, changes and login; `statusline.info` gives the GitHub address, the PR and the papercut count.
-- The pane's address is `footer:<agent pane>/<plugin>/<pane>`. Items that do not fit give way from the end, whole.
local CHAR_W, ICON_W, GAP, MORE_W = 6.2, 16, 10, 14
local SIZE = 12

local function with_tilde(path, home)
    if home ~= nil and home ~= "" and string.sub(path, 1, #home) == home then
        return "~" .. string.sub(path, #home + 1)
    end
    return path
end

local function style(color) return { { font = { size = SIZE } }, { foregroundStyle = color } } end

local function label(icon, text, color)
    local kids = {}
    if icon ~= nil then table.insert(kids, ui.Icon{ name = icon, modifiers = style(color) }) end
    table.insert(kids, ui.Text{ text = text, modifiers = style(color) })
    return ui.Row{ spacing = 4, children = kids }
end

-- The items, left to right (`info` and `pr_info` are the feeds' values, nil until they arrive): { key, text, view }. `text` sizes the item; `view` is what draws.
local function items(v, info, pr_info)
    local agent = v.agent
    local out = {}
    local function add(key, icon, text, color, view)
        table.insert(out, { key = key .. ":" .. text, text = text, icon = icon, view = view or label(icon, text, color) })
    end

    local dir = with_tilde(agent.directory, v.home_dir)
    add("directory", "folder", dir, "blue", ui.Button{ variant = "borderless", action = { reveal = { url = "file://" .. agent.directory } },
        modifiers = { { help = "Show " .. dir .. " in Finder" } }, child = label("folder", dir, "blue") })

    if agent.branch ~= nil then
        local pr = if pr_info ~= nil and type(pr_info.pr) == "table" then pr_info.pr else nil
        local text = if pr then "#" .. pr.number else agent.branch
        local icon = if pr then "arrow.triangle.pull" else "arrow.triangle.branch"
        local url = if pr then pr.url elseif info and info.repo then info.repo .. "/tree/" .. agent.branch else nil
        local view = label(icon, text, "green")
        if url ~= nil then
            local link = ui.Link{ title = text, destination = url, modifiers = { { font = { size = SIZE } }, { help = if pr then agent.branch .. " · open the pull request" else "Open " .. agent.branch .. " on GitHub" } } }
            view = ui.Row{ spacing = 4, children = { ui.Icon{ name = icon, modifiers = style("green") }, link } }
            if pr then text = "#" .. pr.number .. " " .. agent.branch end
        end
        -- The key says whether the item is a link: a keyed row is built once, so a link that arrives later needs a new key.
        add(if url ~= nil then "branch:link" else "branch", icon, text, "green", view)
    end

    local added, removed = agent.added or 0, agent.removed or 0
    if agent.branch ~= nil and added + removed > 0 then
        add("changes", nil, "+" .. added .. " −" .. removed, "green", ui.Row{ spacing = 5, modifiers = { { help = "Lines added and removed against HEAD, untracked files not counted" } }, children = {
            ui.Text{ text = "+" .. added, modifiers = style("green") },
            ui.Text{ text = "−" .. removed, modifiers = style("red") },
        } })
    end

    local cuts = info and info.papercuts or 0
    if cuts > 0 then
        local text = tostring(cuts)
        add("papercuts", "bandage", text, "orange", ui.Row{ spacing = 0, modifiers = { { help = text .. (if cuts == 1 then " papercut" else " papercuts") .. " logged in this repo" } }, children = { label("bandage", text, "orange") } })
    end

    if v.account ~= nil then
        add("profile", "person.crop.circle", v.account.name, "secondary", ui.Row{ spacing = 0, modifiers = { { help = "The " .. agent.harness .. " login this pane runs under" } }, children = { label("person.crop.circle", v.account.name, "secondary") } })
    end
    return out
end

local function width_of(e)
    return #e.text * CHAR_W + (if e.icon ~= nil then ICON_W else 0)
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
    local pane = string.match(data.pane, "^footer:([^/]+)/")
    local last = nil
    local value = ui.computed(function()
        local v = data.feed("wheel.agent.footer", { agent = pane })
        if v ~= nil then last = v end
        return last
    end)
    -- One read per feed, each keeping its last value; both follow the agent's directory.
    local function reader(feed)
        local last_value = nil
        return ui.computed(function()
            local v = value:get()
            if v == nil or v.agent == nil then return last_value end
            local f = data.feed(feed, { target = v.agent.directory })
            if f ~= nil and f.value ~= nil then last_value = f.value end
            return last_value
        end)
    end
    local info, pr = reader("statusline.info"), reader("statusline.pr")
    local rows = ui.computed(function()
        local v = value:get()
        if v == nil or v.agent == nil then return {} end
        local all = items(v, info:get(), pr:get())
        local room = state.width:get()
        if room <= 0 then return all end
        local out, used = {}, 0
        for i, e in ipairs(all) do
            local need = width_of(e) + (if i > 1 then GAP else 0)
            local more = if i < #all then GAP + MORE_W else 0
            if used + need + more > room then
                table.insert(out, { key = "more", text = "…", view = ui.Text{ text = "…", modifiers = style("secondary") } })
                break
            end
            used += need
            table.insert(out, e)
        end
        return out
    end)
    return ui.Row{
        spacing = GAP,
        modifiers = { { frame = { maxWidth = "infinity", alignment = "leading" } }, { onGeometryChange = { type = "geometry" } } },
        children = { ui.each(rows, "key", function(r, _)
            local e = r:get()
            -- A fixed width keeps each item the size of its text, never a share of the row.
            return ui.Row{ spacing = 0, modifiers = { { frame = { width = width_of(e), alignment = "leading" } } }, children = { e.view } }
        end) },
    }
end

return { init = init, update = update, view = view }
