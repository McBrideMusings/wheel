-- The touch fixture: a heading, a 300 pt Canvas that counts its pointer events, and rows enough to scroll the page.
-- State keys are short because the phone's log keeps 300 characters of it: d down, g drag, u up, c cancelled up,
-- x drags ended on the "drag me" view, w wheel (wx, wy its summed deltas), m magnify (mag the last scale, b pinches begun, e pinches ended),
-- out the events whose point lay outside the canvas, seq the last kinds in order.
local HEIGHT = 300
local LETTER = { down = "d", drag = "g", up = "u", wheel = "w", magnify = "m", move = "v" }

return {
    init = function(p)
        return p or { d = 0, g = 0, u = 0, c = 0, w = 0, wx = 0, wy = 0, m = 0, mag = 1, b = 0, e = 0, out = 0, seq = "", width = 0, x = 0 }
    end,
    update = function(s, msg)
        if msg.type == "size" then
            s.width = msg.width
            return
        end
        if msg.type == "dragged" then
            s.x += 1
            return
        end
        if msg.type ~= "pointer" then return end
        local k = msg.kind
        if k == "down" then s.d += 1
        elseif k == "drag" then s.g += 1
        elseif k == "up" then
            s.u += 1
            if msg.cancelled then s.c += 1 end
        elseif k == "wheel" then
            s.w += 1
            s.wx = math.floor(s.wx + msg.dx + 0.5)
            s.wy = math.floor(s.wy + msg.dy + 0.5)
        elseif k == "magnify" then
            s.m += 1
            s.mag = math.floor(msg.magnification * 100 + 0.5) / 100
            if msg.phase == "began" then s.b += 1 elseif msg.phase == "ended" then s.e += 1 end
        end
        if msg.x < 0 or msg.y < 0 or msg.y > HEIGHT or (s.width > 0 and msg.x > s.width) then s.out += 1 end
        local letter = (LETTER[k] or "?") .. (if msg.cancelled then "!" else "")
        if string.sub(s.seq, -#letter) ~= letter or k == "down" or k == "up" then s.seq = string.sub(s.seq .. letter, -12) end
    end,
    view = function(s)
        local rows = { ui.Text("Touch fixture") }
        table.insert(rows, ui.Canvas{
            key = "touch", height = HEIGHT, on_pointer = { type = "pointer" },
            draw = function(ctx, w, h)
                ctx.fillStyle = "fill"
                ctx:beginPath()
                ctx:rect(0, 0, w, h)
                ctx:fill()
                ctx.fillStyle = "fg"
                ctx.font = "13px monospace"
                ctx:fillText("down " .. s.d .. " drag " .. s.g .. " up " .. s.u .. " cancelled " .. s.c, 12, 28)
                ctx:fillText("wheel " .. s.w .. " (" .. s.wx .. ", " .. s.wy .. ")", 12, 52)
                ctx:fillText("magnify " .. s.m .. " x" .. s.mag .. " began " .. s.b .. " ended " .. s.e, 12, 76)
                ctx:fillText("outside " .. s.out .. "  " .. s.seq, 12, 100)
            end,
            modifiers = { { onGeometryChange = { type = "size" } } },
        })
        for i = 1, 60 do
            table.insert(rows, ui.Text("row " .. i))
            -- A scene Canvas, which pans its camera under a finger.
            if i == 9 then
                table.insert(rows, ui.Canvas{ key = "scene", height = 40, bounds = { 0, 0, 400, 40 },
                    ops = { { op = "rect", r = { { 0, 0, 400, 40 } }, fill = "accentFill" } } })
            end
            -- A view with a drag gesture of its own, low enough to stay clear of the drags on the rows.
            if i == 12 then
                table.insert(rows, ui.Text{ text = "drag me", modifiers = { { gesture = { DragGesture = { onEnded = { type = "dragged" } } } } } })
            end
        end
        return ui.Column(rows)
    end,
}
