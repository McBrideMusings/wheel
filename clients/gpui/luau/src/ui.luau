local measure_host, sizes, canvases, feed_host, RECORD = ...
setmetatable(canvases, { __mode = 'k' })
local buffer_len, type_of = buffer.len, typeof
-- ── fine-grained views: ui.state, ui.computed, ui.each ──
-- WheelLuau's prelude (apple/WheelLuau/Sources/WheelLuau/PaneRuntime.swift) with the same records, tracking and keyed
-- each. The GPUI client reconciles whole trees (tree.rs), so a flush reports whether an effect wrote anything and
-- `tree` snapshots the mounted view with every effect's current value, in place of WheelLuau's handles and ViewOps.
-- Each state and computed holds its record at the key `RECORD` (a table the runtime made); the runtime converts one as
-- its value. A record is a state, a computed, an effect (a write to a mounted node) or a scope (an owner of other
-- records). It lives on its object, never in a weak side table: Luau's weak tables are not ephemerons, so a record
-- whose function reached its own object (a computed kept in a table its function reads) would never be collected.
local meta = setmetatable({}, { __mode = "k" })
local nodeOwner = setmetatable({}, { __mode = "k" })
-- A Canvas node's draw: a mounted view draws it again when its size changes.
local canvasDraw = setmetatable({}, { __mode = "k" })
local eachMarks = setmetatable({}, { __mode = "k" })
local current, owner = nil, nil
local queue, sources = {}, {}
local nextId = 0
local sawBinding = false
-- Whether this VM made a state or computed: only then can a node hold a binding.
local madeValue = false
local dirty = false
local root, rootTree = nil, nil

local function record(kind, fn)
    nextId += 1
    local r = { kind = kind, id = nextId, fn = fn, subs = {}, deps = {}, versions = {}, depSet = {}, owned = {}, version = 0, stale = false, ran = false }
    if kind ~= "state" and owner ~= nil then table.insert(owner.owned, r) end
    return r
end

local function track(r)
    local c = current
    if c == nil or c.depSet[r] then return end
    c.depSet[r] = true
    table.insert(c.deps, r)
    table.insert(c.versions, r.version)
    r.subs[c] = true
end

local function unlink(c)
    for _, r in c.deps do r.subs[c] = nil end
    c.deps, c.versions, c.depSet = {}, {}, {}
end

local dispose
local function disposeOwned(r)
    local owned = r.owned
    r.owned = {}
    for _, c in owned do dispose(c) end
end
dispose = function(r)
    if r.disposed then return end
    r.disposed = true
    disposeOwned(r)
    unlink(r)
end

local function markStale(r)
    for c in r.subs do
        if not c.stale then
            c.stale = true
            if c.kind == "effect" then table.insert(queue, c) end
            markStale(c)
        end
    end
end

local function run(c)
    disposeOwned(c)
    unlink(c)
    local prevC, prevO = current, owner
    current, owner = c, c
    local ok, value = pcall(c.fn)
    current, owner = prevC, prevO
    if not ok then
        -- It ran with no dependencies kept: the next refresh runs it again.
        c.stale, c.failed = true, true
        error(value, 0)
    end
    c.failed = false
    if c.kind == "computed" then
        if not c.ran or value ~= c.value or type(value) == "table" then
            c.value = value
            c.version += 1
        end
    else
        if c.ran and c.changed and (c.always or value ~= c.value or type(value) == "table") then c.changed(value) end
        c.value = value
    end
    c.ran = true
end

local function refresh(c)
    if c.disposed or (c.ran and not c.stale) then return end
    local changed = not c.ran or c.failed
    if not changed then
        for i, r in c.deps do
            if r.kind == "computed" then refresh(r) end
            if r.version ~= c.versions[i] then changed = true break end
        end
    end
    c.stale = false
    if changed then run(c) end
end

local function untracked(fn, ...)
    -- Called straight outside a computation, so a memory error stays one.
    if current == nil then return fn(...) end
    local prev = current
    current = nil
    local ok, a, b = pcall(fn, ...)
    current = prev
    if not ok then error(a, 0) end
    return a, b
end

local function source(key)
    local r = sources[key]
    if r == nil then
        local o = owner
        owner = nil
        r = record("state")
        owner = o
        sources[key] = r
    end
    return r
end
local function sizeOf(key) return source("size:" .. key) end

local State = { __metatable = false }
State.__index = State
function State.get(self)
    local r = rawget(self, RECORD)
    track(r)
    return r.value
end
function State.set(self, value)
    local r = rawget(self, RECORD)
    if r == nil or r.kind ~= "state" then error("set is only for a ui.state", 2) end
    if rawequal(r.value, value) and type(value) ~= "table" then return end
    r.value = value
    r.version += 1
    markStale(r)
end

local Computed = { __metatable = false }
Computed.__index = Computed
function Computed.get(self)
    local r = rawget(self, RECORD)
    local ok, err = pcall(refresh, r)
    -- Tracked even when it failed, so its reader runs again once it succeeds.
    track(r)
    if not ok then error(err, 0) end
    return r.value
end

local function state(initial)
    local obj = setmetatable({}, State)
    local r = record("state")
    r.value = initial
    rawset(obj, RECORD, r)
    madeValue = true
    return obj
end

local function computed(fn)
    if type(fn) ~= "function" then error("ui.computed takes a function", 2) end
    local obj = setmetatable({}, Computed)
    rawset(obj, RECORD, record("computed", fn))
    madeValue = true
    return obj
end

local function isNode(v)
    return type(v) == "table" and type(rawget(v, "component")) == "string"
end

-- Whether `v` is or holds a state or computed, outside any node it holds.
local function bound(v, depth)
    if type(v) ~= "table" then return false end
    if rawget(v, RECORD) then return true end
    if depth > 16 or isNode(v) or canvases[v] then return false end
    for _, x in v do
        if bound(x, depth + 1) then return true end
    end
    return false
end

-- `v` with every state and computed in it replaced by its value, read inside the running effect so a change re-runs it.
local function resolve(v, depth)
    if type(v) ~= "table" then return v end
    local r = rawget(v, RECORD)
    if r then
        local x = if r.kind == "state" then State.get(v) else Computed.get(v)
        if x == v or depth > 16 then return x end
        return resolve(x, depth + 1)
    end
    if isNode(v) or canvases[v] or eachMarks[v] or depth > 16 then return v end
    local out = nil
    for k, x in v do
        local y = resolve(x, depth + 1)
        if not rawequal(y, x) then
            out = out or table.clone(v)
            out[k] = y
        end
    end
    return out or v
end

local snapshot, ensureEach

-- Forgets every node of the view that was mounted. These tables have weak keys, and Luau's weak tables are not
-- ephemerons: an entry whose value reaches its own key (a node owned by the computed whose value holds it) is never
-- cleared, so a view mounted again would keep the whole tree of the one before it.
local function forgetNodes()
    table.clear(meta)
    table.clear(nodeOwner)
    table.clear(canvasDraw)
    table.clear(eachMarks)
end

local function snapValue(v, depth)
    if type(v) ~= "table" or canvases[v] or depth > 200 then return v end
    if isNode(v) then return snapshot(v) end
    local out = nil
    for k, x in v do
        local y = snapValue(x, depth + 1)
        if not rawequal(y, x) then
            out = out or table.clone(v)
            out[k] = y
        end
    end
    return out or v
end

local function wrote() dirty = true end

-- An effect per bound property, made the first time the node is drawn, owned by the scope or computation that built
-- the node.
local function register(n)
    local m = { props = {} }
    meta[n] = m
    local prevO = owner
    owner = nodeOwner[n]
    for k, v in n do
        if k ~= "children" and k ~= "component" and bound(v, 0) then
            local e = record("effect", function() return resolve(v, 0) end)
            e.changed = wrote
            m.props[k] = e
            local ok, err = pcall(run, e)
            if not ok then owner = prevO error(err, 0) end
        end
    end
    local draw = canvasDraw[n]
    if draw and m.props.commands == nil then
        -- The first run reads the size the commands were drawn at; a later one draws again. It reads the node's fields
        -- into locals: `meta` has weak keys and Luau's weak tables are not ephemerons, so an effect in `meta[n]` that
        -- reached `n` would keep the node alive for the life of the VM.
        local first, key, drawn = true, n.canvasKey, n.commands
        local e = record("effect", function()
            if first then
                first = false
                track(sizeOf(key))
                return drawn
            end
            return draw()
        end)
        e.changed = wrote
        e.always = true
        m.props.commands = e
        local ok, err = pcall(run, e)
        if not ok then owner = prevO error(err, 0) end
    end
    owner = prevO
    return m
end

local function childList(n)
    local list = {}
    local children = rawget(n, "children")
    if children == nil then return list end
    for _, c in children do
        if eachMarks[c] then
            local each = ensureEach(c, n)
            for _, k in each.order do table.insert(list, snapshot(each.items[k].node)) end
        else
            table.insert(list, snapshot(c))
        end
    end
    return list
end

-- The node as it draws now: each bound property its effect's value, each `ui.each` its items in order.
snapshot = function(n)
    local m = meta[n] or register(n)
    local s = { component = n.component }
    for k, v in n do
        if k == "children" then
            s.children = childList(n)
        elseif k ~= "component" then
            local e = m.props[k]
            s[k] = snapValue(if e then e.value else v, 0)
        end
    end
    return s
end

local function keyOf(each, item, i)
    local key = each.key
    local k = if type(key) == "function" then key(item, i)
              elseif type(key) == "string" and type(item) == "table" then item[key]
              else item
    if type(k) ~= "string" and type(k) ~= "number" then
        error("ui.each: the key of item " .. i .. " is a " .. type(k) .. ", not a string or a number", 0)
    end
    return k
end

-- The keyed list of `each`, kept by an effect: an item whose key stays keeps its node, its scope and its local states and
-- gets the new item through its state; a new key runs `fn`; a key that left is disposed.
ensureEach = function(each, parent)
    if each.effect then return each end
    each.parent = parent
    local prevO = owner
    owner = each.owner
    each.holder = record("scope")
    local e = record("effect", function()
        local list = resolve(each.source, 0)
        if type(list) ~= "table" then list = {} end
        local keys, seen = {}, {}
        untracked(function()
            for i, item in list do
                local k = keyOf(each, item, i)
                if seen[k] then error("ui.each: two items have the key " .. tostring(k), 0) end
                seen[k] = true
                keys[i] = k
            end
        end)
        local changed = #keys ~= #each.order
        for i, item in list do
            local k = keys[i]
            local it = each.items[k]
            if it then
                State.set(it.state, item)
            else
                local scope
                do
                    local o = owner
                    owner = each.holder
                    scope = record("scope")
                    owner = o
                end
                local s = state(item)
                local o = owner
                owner = scope
                local ok, node = pcall(untracked, each.fn, s, k)
                owner = o
                if not ok then dispose(scope) error(node, 0) end
                if not isNode(node) then
                    dispose(scope)
                    error("ui.each: the function must return a component, it returned a " .. type(node), 0)
                end
                if rawget(node, "key") == nil then node.key = k end
                each.items[k] = { scope = scope, state = s, node = node }
                changed = true
            end
            if not changed and each.order[i] ~= k then changed = true end
        end
        for k, it in each.items do
            if not seen[k] then
                dispose(it.scope)
                each.items[k] = nil
                changed = true
            end
        end
        each.order = keys
        return changed
    end)
    e.changed = function(changed) if changed then dirty = true end end
    e.always = true
    each.effect = e
    local ok, err = pcall(run, e)
    owner = prevO
    if not ok then error(err, 0) end
    return each
end

local function each(source, key, fn)
    if type(fn) ~= "function" then error("ui.each(source, key, fn): fn must be a function", 2) end
    if type(key) ~= "string" and type(key) ~= "function" and key ~= nil then
        error("ui.each(source, key, fn): key must be a field name or a function", 2)
    end
    sawBinding = true
    local mark = { source = source, key = key, fn = fn, items = {}, order = {}, owner = owner }
    eachMarks[mark] = true
    return mark
end

-- `data.feed`: the host answers with the feed's key too, and a read inside a computation makes the feed its dependency.
local function feed(name, params)
    local value, stale, key = feed_host(name, params)
    if current ~= nil and type(key) == "string" then track(source("feed:" .. key)) end
    return value, stale
end

local function liveFeeds()
    local out = {}
    for key, r in sources do
        if string.sub(key, 1, 5) == "feed:" and next(r.subs) ~= nil then table.insert(out, string.sub(key, 6)) end
    end
    table.sort(out)
    return out
end

local internals = { feed = feed }

-- `begin`, the module's `view`, then `finish` with what it returned run it once. The runtime calls `view` itself, so a
-- step-budget or memory error reads as it does in a view called straight; when `view` raises, the runtime calls
-- `unmount`. A view that binds a state, a computed or an each is mounted: `finish` returns its tree snapshot and keeps
-- its effects; any other view is the whole-view model and `finish` returns its tree as it built it.
function internals.begin()
    if root then dispose(root) end
    forgetNodes()
    rootTree = nil
    sawBinding = false
    queue, dirty, current = {}, false, nil
    owner = nil
    root = record("scope")
    owner = root
end

function internals.finish(tree)
    owner = nil
    if not sawBinding then
        dispose(root)
        root = nil
        return tree, false
    end
    if not isNode(tree) then error("view returned something that is not a component tree", 0) end
    rootTree = tree
    local snap = snapshot(tree)
    queue, dirty = {}, false
    return snap, true
end

function internals.unmount()
    if root then dispose(root) end
    forgetNodes()
    root, rootTree = nil, nil
    queue, dirty, current, owner = {}, false, nil, nil
end

-- Bumps the source `bump` names (`feed:<key>`, `size:<key>`), if any, then runs every stale effect. Returns whether one
-- wrote a new value or child list.
function internals.flush(bump)
    if bump ~= nil and sources[bump] then
        local r = sources[bump]
        r.version += 1
        markStale(r)
    end
    while #queue > 0 do
        local batch = queue
        queue = {}
        table.sort(batch, function(a, b) return a.id < b.id end)
        for i, e in batch do
            local ok, err = pcall(refresh, e)
            if not ok then
                for j = i + 1, #batch do table.insert(queue, batch[j]) end
                if e.stale then table.insert(queue, e) end
                error(err, 0)
            end
        end
    end
    local wroteAny = dirty
    dirty = false
    return wroteAny
end

-- The feeds the mounted view reads. Asked after `tree`: a new subtree's computations first run there, and read theirs.
function internals.feeds()
    return liveFeeds()
end

-- The mounted view's tree as it draws now.
function internals.tree()
    if rootTree == nil then return nil end
    local snap = snapshot(rootTree)
    dirty = false
    return snap
end

local function node(name, arg)
    local n = { component = name }
    if owner ~= nil then nodeOwner[n] = owner end
    if type(arg) == "string" then
        n.text = arg
        return n
    end
    if type(arg) ~= "table" then return n end
    -- Only a VM that made a state or computed can hold a binding, so a whole-view script pays nothing for the check.
    local check = not sawBinding and madeValue
    for k, v in arg do
        if type(k) ~= "number" then
            n[k] = v
            if check and bound(v, 0) then sawBinding, check = true, false end
        end
    end
    local children = {}
    for i, v in ipairs(arg) do
        children[i] = if type(v) == "string" then { component = "Text", text = v } else v
    end
    if #children > 0 then n.children = children end
    return n
end

local styleTypes = {
    fillStyle = "string", strokeStyle = "string", font = "string",
    lineWidth = "number", globalAlpha = "number",
}
local function numbers(method, ...)
    for i = 1, select("#", ...) do
        if type(select(i, ...)) ~= "number" then
            error("ctx:" .. method .. " expects numbers", 3)
        end
    end
end
local function recorder(commands)
    local style = { fillStyle = "fg", strokeStyle = "fg", lineWidth = 1, font = "10px sans-serif", globalAlpha = 1 }
    local stack = {}
    local methods = {}
    local count = 0
    local function add(command)
        count += 1
        if count > 250000 then
            error("a Canvas draw recorded " .. count .. " commands; the limit is 250,000", 3)
        end
        commands[count] = command
    end
    local function plain(method, count)
        methods[method] = function(_, ...)
            numbers(method, ...)
            if select("#", ...) ~= count then error("ctx:" .. method .. " expects " .. count .. " numbers", 2) end
            add({ method, ... })
        end
    end
    local function bare(method)
        methods[method] = function() add({ method }) end
    end
    for _, m in { "beginPath", "closePath", "fill", "stroke" } do bare(m) end
    for m, count in { moveTo = 2, lineTo = 2, bezierCurveTo = 6, quadraticCurveTo = 4, rect = 4,
                      roundRect = 5, translate = 2, scale = 2, rotate = 1 } do
        plain(m, count)
    end
    methods.arc = function(_, x, y, r, a0, a1, ccw)
        numbers("arc", x, y, r, a0, a1)
        if ccw ~= nil and type(ccw) ~= "boolean" then error("ctx:arc expects a boolean for counterclockwise", 2) end
        add({ "arc", x, y, r, a0, a1, ccw == true })
    end
    methods.save = function()
        local saved = {}
        for k, v in style do saved[k] = v end
        stack[#stack + 1] = saved
        add({ "save" })
    end
    methods.restore = function()
        local saved = stack[#stack]
        if saved then
            stack[#stack] = nil
            for k, v in saved do style[k] = v end
        end
        add({ "restore" })
    end
    methods.fillText = function(_, text, x, y)
        if type(text) ~= "string" then error("ctx:fillText expects text", 2) end
        numbers("fillText", x, y)
        add({ "fillText", text, x, y })
    end
    methods.drawImage = function(_, img, x, y, w, h)
        if type(img) == "table" and type(img.url) == "string" then
            if img.url == "" or #img.url > 2048 then error("ctx:drawImage: url is 1 to 2048 characters", 2) end
            if w == nil or h == nil then error("ctx:drawImage({ url }, x, y, w, h) needs the box's w and h", 2) end
            numbers("drawImage", x, y)
            numbers("drawImage", w, h)
            add({ "drawImageUrl", img.url, x, y, w, h })
            return
        end
        if type(img) ~= "table" or type(img.width) ~= "number" or type(img.height) ~= "number"
            or type_of(img.data) ~= "buffer" then
            error("ctx:drawImage expects { width, height, data = buffer } or { url }", 2)
        end
        numbers("drawImage", x, y)
        if w ~= nil or h ~= nil then numbers("drawImage", w, h) end
        for _, side in { img.width, img.height } do
            if side % 1 ~= 0 or side < 1 or side > 2048 then
                error("ctx:drawImage: an image is 1 to 2048 whole pixels on each side (2048x2048 at most), this one is "
                    .. img.width .. "x" .. img.height, 2)
            end
        end
        local expected = img.width * img.height * 4
        if buffer_len(img.data) ~= expected then
            error("ctx:drawImage: a " .. img.width .. "x" .. img.height .. " image needs " .. expected
                .. " bytes of RGBA, the buffer has " .. buffer_len(img.data), 2)
        end
        local copy = buffer.create(expected)
        buffer.copy(copy, 0, img.data)
        add({ "drawImage", copy, img.width, img.height, x, y, w or img.width, h or img.height })
    end
    methods.measureText = function(_, text)
        if type(text) ~= "string" then error("ctx:measureText expects text", 2) end
        if #text > 10000 then error("ctx:measureText takes at most 10,000 bytes of text", 2) end
        local width, ascent, descent = measure_host(text, style.font)
        return { width = width, fontBoundingBoxAscent = ascent, fontBoundingBoxDescent = descent }
    end
    return setmetatable({}, {
        __index = function(_, k)
            local v = style[k]
            if v ~= nil then return v end
            local method = methods[k]
            if method == nil then
                error("ctx has no field or method '" .. tostring(k) .. "' (see docs/plugin-runtime.md for the Canvas 2D calls ctx has)", 2)
            end
            return method
        end,
        __newindex = function(_, k, v)
            local want = styleTypes[k]
            if want == nil then error("ctx has no field " .. tostring(k), 2) end
            if type(v) ~= want then error("ctx." .. k .. " expects a " .. want, 2) end
            style[k] = v
            add({ "set", k, v })
        end,
        __metatable = false,
    })
end

local function canvas(arg)
    if type(arg) ~= "table" or type(arg.draw) ~= "function" then return node("Canvas", arg) end
    local key = if arg.key == nil then "canvas" else arg.key
    local height = if arg.height == nil then 240 else arg.height
    local function draw()
        if current ~= nil then track(sizeOf(key)) end
        local size = sizes[key]
        local commands = {}
        arg.draw(recorder(commands), if size then size.w else 0, if size then size.h else height)
        canvases[commands] = true
        return commands
    end
    local n = node("Canvas", arg)
    n.draw, n.key, n.on_pointer = nil, nil, nil
    n.height, n.canvasKey, n.pointerAction = height, key, arg.on_pointer
    -- A computed that builds a canvas builds it again at a new size: kit.bind mounts a copy, which has no draw of its own.
    if current ~= nil then track(sizeOf(key)) end
    n.commands = untracked(draw)
    canvasDraw[n] = draw
    return n
end

return setmetatable({}, {
    __index = function(_, name)
        if name == "Canvas" then return canvas end
        if name == "state" then return state end
        if name == "computed" then return computed end
        if name == "each" then return each end
        return function(arg) return node(name, arg) end
    end,
    __metatable = false,
}), internals
