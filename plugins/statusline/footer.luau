-- The line under an agent's composer, laid out like a Claude Code status line: the repo, the folder in it the agent works
-- in, the branch (or its open pull request), the lines changed, the papercuts logged and the login. `wheel.agent.footer`
-- gives the agent's directory, branch, changes and login; `statusline.info` gives the repo's name, root and GitHub
-- address and the papercut count; `statusline.pr` the open pull request. What a click does is drawn as a chip.
-- The pane's address is `footer:<agent pane>/<plugin>/<pane>`. Items that do not fit give way from the end, whole.
local CHAR_W, DIGIT_W, ICON_W, GAP, MORE_W, CHIP_W = 6.2, 7.4, 18, 12, 14, 28
local SIZE = 12
local PAPERCUT_ICON = "sparkle"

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

-- An item with an action is drawn as a chip: an outlined, rounded box around its content and a small arrow that says
-- it is a button.
local function arrow()
    return ui.Icon{ name = "arrow.up.right", modifiers = { { font = { size = 9 } }, { foregroundStyle = "secondary" } } }
end

local function chip(inner)
    return ui.Row{ spacing = 0, modifiers = { { padding = { 1, 7 } }, { overlay = { stroke = "separator", cornerRadius = 6 } } }, children = { inner } }
end

local function reveal_chip(icon, text, color, path, help)
    local kids = { ui.Icon{ name = icon, modifiers = style(color) }, ui.Text{ text = text, modifiers = style(color) }, arrow() }
    return chip(ui.Button{ variant = "borderless", action = { reveal = { url = "file://" .. path } },
        modifiers = { { help = help } }, child = ui.Row{ spacing = 4, children = kids } })
end

local function link_chip(icon, text, color, url, help)
    return chip(ui.Row{ spacing = 4, modifiers = { { help = help } }, children = { ui.Icon{ name = icon, modifiers = style(color) },
        ui.Link{ title = text, destination = url, modifiers = { { font = { size = SIZE } } } }, arrow() } })
end

-- The items, left to right (`info` and `pr_info` are the feeds' values, nil until they arrive): { key, text, icon, chip, view }.
-- `text` and `icon` size the item; `chip` adds the box's padding; `view` is what draws.
local function items(v, info, pr_info, pane)
    local agent = v.agent
    local out = {}
    -- The key carries what the view was built from: a keyed row is built once, so a changed view needs a new key.
    local function add(key, icon, text, view, is_chip)
        table.insert(out, { key = key .. ":" .. text, text = text, icon = icon, chip = is_chip == true, view = view })
    end

    if v.account ~= nil then
        local name = v.account.name
        local inner = if v.home ~= nil
            then chip(ui.Button{ variant = "borderless", action = { type = "open", dir = v.home, pane = pane },
                modifiers = { { help = "Open " .. v.home .. " in Wheel" } },
                child = ui.Row{ spacing = 4, children = { ui.Icon{ name = "person.crop.circle", modifiers = style("secondary") }, ui.Text{ text = name, modifiers = style("secondary") }, arrow() } } })
            else label("person.crop.circle", name, "secondary")
        add("profile", "person.crop.circle", name, inner, v.home ~= nil)
    end

    local root = info and info.root
    if root ~= nil then
        local name = info.name or root
        if info.repo ~= nil then
            add("repo:link", "book.closed", name, link_chip("book.closed", name, "blue", info.repo, "Open " .. name .. " on GitHub"), true)
        else
            add("repo", "book.closed", name, reveal_chip("book.closed", name, "blue", root, "Show " .. name .. " in Finder"), true)
        end
        -- Where in the repo the agent works, when that is not the top.
        if agent.directory ~= root and string.sub(agent.directory, 1, #root + 1) == root .. "/" then
            local sub = string.sub(agent.directory, #root + 2)
            add("dir", "folder", sub, reveal_chip("folder", sub, "blue", agent.directory, "Show " .. sub .. " in Finder"), true)
        end
    else
        local dir = with_tilde(agent.directory, v.home_dir)
        add("dir", "folder", dir, reveal_chip("folder", dir, "blue", agent.directory, "Show " .. dir .. " in Finder"), true)
    end


    if agent.branch ~= nil then
        local pr = if pr_info ~= nil and type(pr_info.pr) == "table" then pr_info.pr else nil
        local text = if pr then "#" .. pr.number .. " " .. agent.branch else agent.branch
        local icon = if pr then "arrow.triangle.pull" else "arrow.triangle.branch"
        local url = if pr then pr.url elseif info and info.repo then info.repo .. "/tree/" .. agent.branch else nil
        if url ~= nil then
            local help = if pr then "Open the pull request" else "Open " .. agent.branch .. " on GitHub"
            add("branch:link", icon, text, link_chip(icon, text, "green", url, help), true)
        else
            add("branch", icon, text, label(icon, text, "green"))
        end
    end

    local cuts = info and info.papercuts or 0
    if cuts > 0 then
        local text = tostring(cuts)
        add("papercuts", PAPERCUT_ICON, text, ui.Row{ spacing = 0, modifiers = { { help = text .. (if cuts == 1 then " papercut" else " papercuts") .. " logged in this repo" } }, children = { label(PAPERCUT_ICON, text, "orange") } })
    end

    local added, removed = agent.added or 0, agent.removed or 0
    if agent.branch ~= nil and added + removed > 0 then
        add("changes", nil, "+" .. added .. " −" .. removed, ui.Row{ spacing = 5, modifiers = { { help = "Lines added and removed against HEAD, untracked files not counted" } }, children = {
            ui.Text{ text = "+" .. added, modifiers = style("green") },
            ui.Text{ text = "−" .. removed, modifiers = style("red") },
        } })
    end

    return out
end

-- The text's width at 12 pt: digits are wider than the average letter.
local function text_width(text)
    local digits = #string.gsub(text, "%D", "")
    return (#text - digits) * CHAR_W + digits * DIGIT_W
end

local function width_of(e)
    return text_width(e.text) + (if e.icon ~= nil then ICON_W else 0) + (if e.chip then CHIP_W else 0)
end

local function init(previous)
    local state = previous or {}
    if state.width == nil then state.width = ui.state(0) end
    return state
end

local function update(state, msg)
    if msg.type == "geometry" then
        state.width:set(msg.width)
    elseif msg.type == "open" then
        wheel.action("statusline.open", { pane = msg.pane, dir = msg.dir })
    end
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
        local all = items(v, info:get(), pr:get(), pane)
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
