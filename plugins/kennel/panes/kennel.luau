-- The kennel pane: the routes kennel keeps (add, remove, prune), the profile this space's folder gets, and what a
-- harness (Claude, Codex or pi) gets in this project or globally: skills, guidance, permissions, hooks, MCP servers,
-- the vault and kennel doctor's checks. A row's menu runs the vault's write commands on what it lists (move a skill into
-- the vault, unlink it, install, copy, update, remove) and opens a listed file's history: its commits, and its text now
-- or at one of them.
--
-- Every value is a kennel command's output through Wheel's command backend (wheel-plugin.toml): `routes`, `which`
-- and `doctor` are kennel's text lines, `harness`, `vault` and `file_log` its JSON, `file_show` its text. Each feed's
-- value is {value, error}.
--
-- The view binds ui.state and ui.computed, so it runs once (docs/plugin-runtime.md, Bound state): the parts under the
-- chips are a ui.each keyed by what they are, so a change of view swaps them, and a feed's new value re-runs only the
-- computeds that read it.

local NONE = {}

-- `node` with the page's base font, 13 pt, the Mac's body size, so the page reads the same on a phone; outermost, so a font the
-- node sets itself still wins.
local function with_base_font(node)
    local n = table.clone(node)
    n.modifiers = table.clone(node.modifiers or {})
    table.insert(n.modifiers, { font = { size = 13 } })
    return n
end

-- A TextField's modifiers: `modifiers` around a filled, bordered box, so the field reads as something to tap on a dark page.
local function field_box(modifiers)
    local m = {
        { textFieldStyle = "plain" }, { padding = { vertical = 8, horizontal = 10 } }, { background = "controlBackground" },
        { clipShape = { cornerRadius = 8 } }, { overlay = { stroke = "separator", cornerRadius = 8 } },
    }
    for _, x in modifiers do table.insert(m, x) end
    return m
end


local VIEWS = {
    { "routes", "Routes" }, { "skills", "Skills" }, { "guidance", "Guidance" }, { "permissions", "Permissions" },
    { "hooks", "Hooks" }, { "mcp", "MCP" }, { "vault", "Vault" }, { "doctor", "Doctor" },
}
local HARNESSES = { { "claude", "Claude" }, { "codex", "Codex" }, { "pi", "pi" } }
local SCOPES = { { "project", "This project" }, { "global", "Global" } }

local function is_state(v) return type(v) == "table" and v.get ~= nil end

-- Each field a ui.state; a reload keeps the ones it carries over and wraps a plain value an older script left.
local DEFAULTS = { view = "routes", harness = "claude", scope = "project", path = "", profile = "", permanent = false, out = "" }

local function init(previous)
    local s = previous or {}
    for k, v in DEFAULTS do
        if not is_state(s[k]) then s[k] = ui.state(if s[k] == nil then v else s[k]) end
    end
    -- file is the file whose history shows ({path, section, scope, harness}, nil for none), rev the commit whose text
    -- shows ("" for the file now, nil for the list of commits), confirm the vault write waiting on its answer.
    for _, k in { "file", "rev", "confirm" } do
        if not is_state(s[k]) then s[k] = ui.state(s[k]) end
    end
    return s
end

local function first(v)
    if type(v) == "table" then return v[1] end
    return v
end

-- What an action answered, as one line for the status text.
local function said(msg)
    if msg.error then return msg.error end
    local r = msg.result or NONE
    local text = string.gsub(string.gsub((r.stdout or "") .. (r.stderr or ""), "^%s+", ""), "%s+$", "")
    text = string.gsub(text, "^kennel: ", "")
    if r.code == 0 then return if text == "" then "Done." else text end
    return "exit " .. tostring(r.code) .. ": " .. text
end

local function update(s, msg)
    if msg.action ~= nil then
        s.out:set(said(msg))
        if msg.action == "kennel.route_add" and msg.result and msg.result.code == 0 then s.path:set("") end
    -- A change of view, harness or scope drops a waiting confirmation, which named the old one's rows.
    elseif msg.type == "view" then
        s.view:set(first(msg.value) or s.view:get())
        s.file:set(nil)
        s.rev:set(nil)
        s.confirm:set(nil)
    elseif msg.type == "harness" then
        s.harness:set(first(msg.value) or s.harness:get())
        s.confirm:set(nil)
    elseif msg.type == "scope" then
        s.scope:set(first(msg.value) or s.scope:get())
        s.confirm:set(nil)
    elseif msg.type == "path" then s.path:set(msg.value or "")
    elseif msg.type == "profile" then s.profile:set(first(msg.value) or "")
    elseif msg.type == "permanent" then s.permanent:set(msg.value == true)
    elseif msg.type == "add" then
        -- The button carries the path and profile the view shows, defaults included (the space's folder, the first profile).
        wheel.action("kennel.route_add", { path = msg.path, profile = msg.profile, permanent = s.permanent:get(), dir = msg.dir })
    elseif msg.type == "rm" then
        wheel.action("kennel.route_rm", { path = msg.path, dir = msg.dir })
    elseif msg.type == "prune" then
        wheel.action("kennel.route_prune", { dir = msg.dir })
    elseif msg.type == "vault" then
        -- A vault write from a row's menu; one that moves something to the Trash asks first.
        if msg.ask then s.confirm:set(msg) else wheel.action("kennel." .. msg.name, msg.args) end
    elseif msg.type == "confirmed" then
        local c = s.confirm:get()
        if c then wheel.action("kennel." .. c.name, c.args) end
        s.confirm:set(nil)
    elseif msg.type == "unconfirmed" then s.confirm:set(nil)
    elseif msg.type == "history" then
        s.file:set(msg.file)
        s.rev:set(nil)
    elseif msg.type == "commit" then s.rev:set(msg.id)
    elseif msg.type == "now" then s.rev:set("")
    elseif msg.type == "commits" then s.rev:set(nil)
    elseif msg.type == "close_history" then
        s.file:set(nil)
        s.rev:set(nil)
    end
end

-- ───────────────────────────── reading kennel's text ─────────────────────────────

-- `kennel route list`: the routes (path, profile, status) and the profiles (name, homes).
local function parse_routes(lines)
    local routes, profiles, part = {}, {}, nil
    for _, l in lines or NONE do
        if string.match(l, "^Routes") then part = "routes"
        elseif string.match(l, "^Profiles") then part = "profiles"
        elseif part == "routes" then
            local path, profile, status = string.match(l, "^%s+(.-)%s+→%s+(%S+)(.*)$")
            if path then
                status = string.gsub(string.gsub(status, "^%s*%[", ""), "%]%s*$", "")
                table.insert(routes, { path = path, profile = profile, status = status })
            end
        elseif part == "profiles" then
            local name, homes = string.match(l, "^%s+(%S+)%s+(.*)$")
            if name then table.insert(profiles, { name = name, homes = homes }) end
        end
    end
    return routes, profiles
end

-- `kennel which`: tab-separated key and value lines.
local function parse_which(lines)
    local out = {}
    for _, l in lines or NONE do
        local k, v = string.match(l, "^([^\t]+)\t(.*)$")
        if k then table.insert(out, { k, v }) end
    end
    return out
end

local function leaf(path)
    return string.match(path or "", "([^/]*)$") or path
end

-- ───────────────────────────── pieces ─────────────────────────────

-- A table cell; a `mono` cell is 11 pt unless it names a size.
local function cell(key, text, extra)
    local c = { key = key, text = text or "" }
    if extra then for k, v in extra do c[k] = v end end
    if c.mono then c.size = c.size or 11 end
    return c
end

local function col(key, label, width)
    return { key = key, label = label, width = width, sortable = true }
end

-- A menu of `options` ({value, label} pairs, or a computed of them) showing `value`, a state or a computed.
local function picker(options, value, on_change)
    local opts = ui.computed(function()
        local out = {}
        for _, o in if is_state(options) then options:get() else options do table.insert(out, { label = o[2], value = o[1] }) end
        return out
    end)
    return ui.ChoicePicker{
        variant = "mutuallyExclusive", displayStyle = "menu", options = opts, value = ui.computed(function() return { value:get() } end),
        on_change = on_change, modifiers = { { fixedSize = { horizontal = true } } },
    }
end

-- The error of the feed `read` returns, in red.
local function feed_error(read)
    return ui.Text{ text = ui.computed(function() return read().error or "" end), modifiers = { { foregroundStyle = "red" }, { lineLimit = 3 } } }
end

local function table_node(columns, sections, empty)
    return ui.Table{ columns = columns, sections = sections, empty = empty, rowAction = { type = "noop" } }
end

-- A menu item that runs a vault write; `ask` is the question a confirmation puts first.
local function vault_item(label, name, args, ask)
    return { label = label, action = { type = "vault", name = name, args = args, ask = ask, label = label } }
end

-- Menu items opening the history of each listed file: `paths` are absolute, `where` is {section, scope, harness}, the
-- listing the gate looks the path up in.
local function history_items(paths, where)
    local items = {}
    for _, p in paths do
        if p and p ~= "" then
            table.insert(items, { label = "History of " .. leaf(p), action = { type = "history", file = {
                path = p, section = where.section, scope = where.scope, harness = where.harness,
            } } })
        end
    end
    return items
end

local function append(list, more)
    for _, v in more do table.insert(list, v) end
    return list
end

-- The absolute paths of the files one harness entry lists, as the gate reads them.
local function entry_files(e)
    local out = {}
    if e.files then
        for _, f in e.files do table.insert(out, e.path .. "/" .. f) end
    elseif e.path then
        table.insert(out, e.path)
    end
    if e.file then table.insert(out, e.file) end
    if e.script then table.insert(out, e.script) end
    return out
end

-- ───────────────────────────── the views ─────────────────────────────
--
-- Each part reads its feeds and states inside a computed, so it is drawn once and only what changed is written.

-- What the routes view draws: each part by its key.
local function routes_parts(s, f)
    local dir = f.dir
    local profiles = ui.computed(function() return select(2, parse_routes(f.routes().value)) end)
    local profile = ui.computed(function()
        local p = s.profile:get()
        local ps = profiles:get()
        if p == "" and #ps > 0 then return ps[1].name end
        return p
    end)
    local path = ui.computed(function()
        local p = s.path:get()
        return if p == "" then dir or "" else p
    end)
    return {
        here = function()
            return ui.Text{ text = ui.computed(function()
                local here = {}
                for _, kv in parse_which(f.which().value) do table.insert(here, kv[1] .. ": " .. kv[2]) end
                return "This folder (" .. leaf(dir) .. ")  " .. table.concat(here, " · ")
            end), modifiers = { { lineLimit = 2 } } }
        end,
        which_error = function() return feed_error(f.which) end,
        controls = function()
            local options = ui.computed(function()
                local out = {}
                for _, p in profiles:get() do table.insert(out, { p.name, p.name }) end
                return out
            end)
            return ui.Row{
                ui.TextField{ label = "Path", value = path, on_change = { type = "path" }, modifiers = field_box({ { frame = { maxWidth = "infinity" } } }) },
                picker(options, profile, { type = "profile" }),
                ui.CheckBox{ label = "Permanent", value = s.permanent, on_change = { type = "permanent" } },
                ui.Button{ child = ui.Text("Add route"), action = ui.computed(function()
                    return { type = "add", dir = dir, path = path:get(), profile = profile:get() }
                end) },
                ui.Button{ child = ui.Text("Prune expired"), action = { type = "prune", dir = dir } },
            }
        end,
        routes_error = function() return feed_error(f.routes) end,
        table = function()
            return table_node(
                { col("path", "Path", nil), col("profile", "Profile", 120), col("status", "Status", 260) },
                ui.computed(function()
                    local routes, ps = parse_routes(f.routes().value)
                    local rows = {}
                    for _, r in routes do
                        table.insert(rows, {
                            id = r.path, path = r.path, depth = 0,
                            menu = { { label = "Remove route", action = { type = "rm", path = r.path, dir = dir } } },
                            cells = {
                                cell("path", r.path, { mono = true }), cell("profile", r.profile),
                                cell("status", r.status, { tone = if string.find(r.status, "IGNORED") or string.find(r.status, "EXPIRED") then "bad" else "muted" }),
                            },
                        })
                    end
                    local profile_rows = {}
                    for _, p in ps do
                        table.insert(profile_rows, {
                            id = "profile:" .. p.name, path = "profile:" .. p.name, depth = 0, menu = {},
                            cells = { cell("path", p.name), cell("profile", ""), cell("status", p.homes, { tone = "muted" }) },
                        })
                    end
                    return { { title = "Routes", count = #rows, rows = rows }, { title = "Profiles", count = #profile_rows, rows = profile_rows } }
                end),
                "No routes."
            )
        end,
    }
end

-- One harness section's rows for one block of `kennel harness show <section> --json`.
local function entry_cells(section, e)
    if section == "skills" then
        return { cell("name", e.name), cell("detail", (if e.vault then "vault · " else "") .. #(e.files or NONE) .. " files"), cell("where", e.path, { mono = true, tone = "muted" }) }
    elseif section == "guidance" then
        return { cell("name", e.rel or leaf(e.path)), cell("detail", ""), cell("where", e.path, { mono = true, tone = "muted" }) }
    elseif section == "permissions" then
        return { cell("name", e.rule, { mono = true }), cell("detail", e.decision, { tone = if e.decision == "deny" then "bad" elseif e.decision == "allow" then "ok" else "muted" }), cell("where", e.file, { mono = true, tone = "muted" }) }
    elseif section == "hooks" then
        local what = (e.event or "") .. (if e.matcher and e.matcher ~= "" then " · " .. e.matcher else "")
        return { cell("name", what), cell("detail", e.command or e.script, { mono = true }), cell("where", e.file, { mono = true, tone = "muted" }) }
    end
    local cmd = e.command or e.url or ""
    for _, a in e.args or NONE do cmd ..= " " .. a end
    return { cell("name", e.name), cell("detail", (e.type or "") .. "  " .. cmd, { mono = true }), cell("where", e.file, { mono = true, tone = "muted" }) }
end

local DETAIL = { skills = "Files", guidance = "", permissions = "Decision", hooks = "Command", mcp = "Server" }
local NAME = { skills = "Skill", guidance = "File", permissions = "Rule", hooks = "Event", mcp = "Name" }

local function harness_parts(s, f)
    return {
        controls = function()
            return ui.Row{
                picker(HARNESSES, s.harness, { type = "harness" }),
                picker(SCOPES, s.scope, { type = "scope" }),
                ui.Text{ text = ui.computed(function()
                    local home = ((f.harness().value or NONE).scope or NONE).home
                    return if home then "home " .. home else ""
                end), modifiers = { { lineLimit = 1 } } },
            }
        end,
        error = function() return feed_error(f.harness) end,
        table = function()
            local columns = ui.computed(function()
                local v = s.view:get()
                return { col("name", NAME[v], 260), col("detail", DETAIL[v], nil), col("where", "Where", 320) }
            end)
            return table_node(columns, ui.computed(function()
                local view, harness, scope = s.view:get(), s.harness:get(), f.scope()
                local sections = {}
                for bi, b in (f.harness().value or NONE).blocks or NONE do
                    local rows = {}
                    for i, e in b.entries or NONE do
                        local id = bi .. ":" .. i
                        local menu = {}
                        if view == "skills" then
                            local args = { path = e.path, scope = scope, harness = harness }
                            if e.vault then
                                table.insert(menu, vault_item("Unlink: keep a recorded copy here", "vault_unlink", args))
                            else
                                table.insert(menu, vault_item("Move into the vault", "vault_add", args,
                                    "Move " .. e.path .. " into the vault? kennel links it back and moves the original folder to the Trash."))
                            end
                        end
                        append(menu, history_items(entry_files(e), { section = view, scope = scope, harness = harness }))
                        table.insert(rows, { id = id, path = id, depth = 0, menu = menu, cells = entry_cells(view, e) })
                    end
                    -- The block's folder is in each row's Where cell, so the title names the scope and the folder's last part.
                    table.insert(sections, { title = (b.scope or "") .. "  " .. leaf(b.path), count = #rows, rows = rows })
                end
                return sections
            end), "Nothing here.")
        end,
    }
end

-- `kennel vault ls --json`: skills and snippets are {name, item, path, files}; copies are {path, item, rev, head,
-- behind}, a copy behind when the vault has a newer commit of its item.
local function vault_sections(s, f)
    local dir = f.dir
    local v = f.vault().value or NONE
    local harness = s.harness:get()
    -- Where Copy puts a skill: the first skills folder of this project's block for the chosen harness.
    local into = nil
    if dir then
        for _, b in (f.skills().value or NONE).blocks or NONE do
            if b.scope == "project" and b.dirs and b.dirs[1] then into = b.dirs[1]; break end
        end
    end
    local hname = harness
    for _, o in HARNESSES do if o[1] == harness then hname = o[2] end end
    local function menu_for(kind, e)
        local m = {}
        if kind == "skill" then
            table.insert(m, vault_item("Install for " .. hname .. " globally", "vault_install", { item = e.item, harness = harness, project = "" }))
            if dir then
                table.insert(m, vault_item("Install for " .. hname .. " in this project", "vault_install", { item = e.item, harness = harness, project = dir }))
            end
            if into then
                table.insert(m, vault_item("Copy into this project's " .. hname .. " skills", "vault_copy",
                    { item = e.item, path = into .. "/" .. leaf(e.item), scope = dir, harness = harness }))
            end
        end
        table.insert(m, vault_item("Remove from the vault", "vault_rm", { item = e.item },
            "Remove " .. e.item .. " from the vault? kennel moves it to the Trash, and refuses while a link points at it."))
        local paths = {}
        if kind == "skill" then
            for _, p in e.files or NONE do table.insert(paths, e.path .. "/" .. p) end
        else
            table.insert(paths, e.path)
        end
        return append(m, history_items(paths, { section = "vault", scope = "", harness = "" }))
    end
    local function items(list, kind)
        local rows = {}
        for i, e in list or NONE do
            local id = kind .. ":" .. i
            table.insert(rows, { id = id, path = id, depth = 0, menu = menu_for(kind, e), cells = {
                cell("name", e.name or e.item), cell("detail", if e.files then #e.files .. " files" else ""),
                cell("where", e.path, { mono = true, tone = "muted" }),
            } })
        end
        return rows
    end
    local function copies_of(list)
        local rows = {}
        for i, e in list or NONE do
            local id = "copy:" .. i
            local state, tone = "current", "ok"
            if e.head == nil or e.head == "" then state, tone = "item gone from the vault", "bad"
            elseif e.behind then state, tone = "behind " .. string.sub(e.head, 1, 7), "warn" end
            local menu = {}
            if e.behind then
                table.insert(menu, vault_item("Update to the vault's commit", "vault_update", { path = e.path }))
            end
            table.insert(rows, { id = id, path = id, depth = 0, menu = menu, cells = {
                cell("name", e.item), cell("detail", state, { tone = tone }), cell("where", e.path, { mono = true, tone = "muted" }),
            } })
        end
        return rows
    end
    local skills, snippets, copies = items(v.skills, "skill"), items(v.snippets, "snippet"), copies_of(v.copies)
    return {
        { title = "Skills", count = #skills, rows = skills },
        { title = "Snippets", count = #snippets, rows = snippets },
        { title = "Copies", count = #copies, rows = copies },
    }
end

local function vault_parts(s, f)
    return {
        controls = function()
            return ui.Row{
                picker(HARNESSES, s.harness, { type = "harness" }),
                ui.Text{ text = ui.computed(function() return "Vault " .. ((f.vault().value or NONE).dir or "") end), modifiers = { { lineLimit = 1 } } },
            }
        end,
        error = function() return feed_error(f.vault) end,
        table = function()
            return table_node(
                { col("name", "Item", 260), col("detail", "State", 160), col("where", "Where", nil) },
                ui.computed(function() return vault_sections(s, f) end),
                "The vault is empty."
            )
        end,
    }
end

local function doctor_sections(lines)
    local sections, rows, title = {}, {}, nil
    local function close()
        if title then table.insert(sections, { title = title, count = #rows, rows = rows }) end
        rows = {}
    end
    for i, l in lines or NONE do
        local status, rest = string.match(l, "^(%S+)%s%s+(.*)$")
        if status then
            local id = "d" .. i
            table.insert(rows, { id = id, path = id, depth = 0, menu = {}, cells = {
                cell("check", rest, { mono = true }), cell("status", status, { tone = if status == "ok" then "ok" else "bad" }),
            } })
        elseif string.match(l, "^%s") then
            -- An indented line with no status is kennel's note for a part with nothing to check, `(no [hooks] opt-in)`.
            local id = "d" .. i
            table.insert(rows, { id = id, path = id, depth = 0, menu = {}, cells = {
                cell("check", (string.gsub(l, "^%s+", "")), { tone = "muted" }), cell("status", ""),
            } })
        elseif l ~= "" then
            close()
            title = l
        end
    end
    close()
    return sections
end

local function doctor_parts(f)
    return {
        error = function() return feed_error(f.doctor) end,
        table = function()
            return table_node({ col("check", "Check", nil), col("status", "", 60) },
                ui.computed(function() return doctor_sections(f.doctor().value) end), "kennel doctor printed nothing.")
        end,
    }
end

-- One file's history: its commits (a row shows the file at that commit), or its text now or at a commit.
local function history_parts(s, f)
    return {
        head = function()
            return ui.Row{
                ui.Button{ child = ui.Text("Back"), action = { type = "close_history" } },
                ui.Text{ text = ui.computed(function() return "History of " .. ((s.file:get() or NONE).path or "") end), modifiers = { { lineLimit = 1 } } },
            }
        end,
        log_buttons = function() return ui.Row{ ui.Button{ child = ui.Text("Show the file now"), action = { type = "now" } } } end,
        log_error = function() return feed_error(f.log) end,
        log = function()
            return ui.Table{
                empty = "No commit touched this file.", rowAction = { type = "commit" },
                columns = { col("commit", "Commit", 90), col("date", "Date", 140), col("subject", "Subject", nil) },
                sections = ui.computed(function()
                    local rows = {}
                    for _, c in f.log().value or NONE do
                        table.insert(rows, { id = c.commit, path = c.commit, depth = 0, menu = {}, cells = {
                            cell("commit", c.short, { mono = true }), cell("date", (string.gsub(string.sub(c.date or "", 1, 16), "T", " "))), cell("subject", c.subject),
                        } })
                    end
                    return { { title = "Commits", count = #rows, rows = rows } }
                end),
            }
        end,
        show_buttons = function()
            return ui.Row{
                ui.Button{ child = ui.Text("Commits"), action = { type = "commits" } },
                ui.Text{ text = ui.computed(function()
                    local rev = s.rev:get() or ""
                    return if rev == "" then "now" else "at " .. string.sub(rev, 1, 8)
                end), modifiers = { { lineLimit = 1 } } },
            }
        end,
        show_error = function() return feed_error(f.show) end,
        show = function()
            return ui.Text{ text = ui.computed(function() return f.show().value or "" end),
                modifiers = { { font = { size = 12, design = "monospaced" } }, { textSelection = true } } }
        end,
    }
end

-- The confirmation a write that moves something to the Trash waits on; always in the tree, presented when one waits.
local function confirm_dialog(s)
    return ui.ConfirmationDialog{
        title = ui.computed(function() local c = s.confirm:get() return if c then c.ask else "" end),
        presented = ui.computed(function() return s.confirm:get() ~= nil end),
        buttons = ui.computed(function()
            local c = s.confirm:get()
            return { { title = if c then c.label else "", role = "destructive", action = { type = "confirmed" } } }
        end),
        dismissAction = { type = "unconfirmed" },
    }
end

-- Readers of each feed the pane shows, each `{value, error}` or empty until the feed answers. Called inside a
-- computed, a read makes that feed its dependency.
local function feeds(s, data)
    local dir = data.cwd
    local f = { dir = dir }
    local function read(name, params) return data.feed(name, params) or NONE end
    function f.scope() return if s.scope:get() == "global" or not dir then "global" else dir end
    function f.routes() return read("kennel.routes", { dir = dir }) end
    function f.which() return read("kennel.which", { dir = dir }) end
    function f.doctor() return read("kennel.doctor", { dir = dir }) end
    function f.vault() return read("kennel.vault", { dir = dir }) end
    function f.harness() return read("kennel.harness", { section = s.view:get(), scope = f.scope(), harness = s.harness:get(), dir = dir }) end
    function f.skills() return read("kennel.harness", { section = "skills", scope = dir, harness = s.harness:get(), dir = dir }) end
    local function file_params()
        local file = s.file:get() or NONE
        return { path = file.path, section = file.section, scope = file.scope, harness = file.harness }
    end
    function f.log() return read("kennel.file_log", file_params()) end
    function f.show()
        local params = file_params()
        params.rev = s.rev:get()
        return read("kennel.file_show", params)
    end
    return f
end

-- Each view's parts in the order they are drawn: a part named with the feed it shows an error for is drawn only while
-- that feed has one.
local ORDER = {
    routes = { "here", { "which_error", "which" }, "controls", { "routes_error", "routes" }, "table" },
    harness = { "controls", { "error", "harness" }, "table" },
    vault = { "controls", { "error", "vault" }, "table" },
    doctor = { { "error", "doctor" }, "table" },
    log = { "head", "log_buttons", { "log_error", "log" }, "log" },
    show = { "head", "show_buttons", { "show_error", "show" }, "show" },
}

local function view(s, data)
    local f = feeds(s, data)
    local function kind()
        if s.file:get() then return if s.rev:get() == nil then "log" else "show" end
        local v = s.view:get()
        if v == "routes" or v == "vault" or v == "doctor" then return v end
        return "harness"
    end
    -- The keys of the parts shown, `<kind>/<part>`: the list changes only when the view or a feed's error does.
    local shown = ui.computed(function()
        local k = kind()
        local out = {}
        for _, p in ORDER[k] do
            if type(p) == "string" then
                table.insert(out, k .. "/" .. p)
            elseif f[p[2]]().error then
                table.insert(out, k .. "/" .. p[1])
            end
        end
        return out
    end)
    local function part(_, key)
        local k, name = string.match(key, "^(%w+)/(.+)$")
        local parts
        if k == "routes" then parts = routes_parts(s, f)
        elseif k == "harness" then parts = harness_parts(s, f)
        elseif k == "vault" then parts = vault_parts(s, f)
        elseif k == "doctor" then parts = doctor_parts(f)
        else parts = history_parts(s, f) end
        return parts[name]()
    end
    local opts = {}
    for _, v in VIEWS do table.insert(opts, { label = v[2], value = v[1] }) end
    return ui.Column{
        modifiers = { { padding = 12 } }, spacing = 8,
        ui.ChoicePicker{
            variant = "mutuallyExclusive", displayStyle = "chips", options = opts,
            value = ui.computed(function() return { s.view:get() } end),
            on_change = { type = "view" },
        },
        ui.each(shown, nil, part),
        ui.Text{ text = s.out, modifiers = { { lineLimit = 2 } } },
        confirm_dialog(s),
    }
end

return { init = init, update = update, view = function(s, d) return with_base_font(view(s, d)) end }
