-- Look and feel of windows. Written by digit: Settings > Desktop > Corners sets the rounding,
-- Settings > Compositor the gaps, borders, shadows and blur.
-- Change the rest in user.lua, which loads after this.

hl.config({
    general = {
        resize_on_border = true,
    },
    decoration = {
        rounding = {{rounding}},
        rounding_power = 2,
    },
    animations = { enabled = true },
})

-- How long motion takes against its usual time: Settings > Appearance > Animation speed.
local pace = {{pace}}

hl.curve("linear", { type = "bezier", points = { { 0, 0 }, { 1, 1 } } })
hl.curve("md3_standard", { type = "bezier", points = { { 0.2, 0 }, { 0, 1.0 } } })
hl.curve("md3_decel", { type = "bezier", points = { { 0.05, 0.7 }, { 0.1, 1 } } })
hl.curve("md3_accel", { type = "bezier", points = { { 0.3, 0 }, { 0.8, 0.15 } } })
hl.curve("soft", { type = "bezier", points = { { 0.26, 0.26 }, { 0.15, 1 } } })
hl.curve("md2", { type = "bezier", points = { { 0.4, 0 }, { 0.2, 1 } } })

-- For Settings > Windows > Spring motion. A spring never bounces here, and goes on from the speed
-- it has when it's sent elsewhere on the way. Each is 99% there after the time it's named for;
-- "speed" does nothing for a spring. Hyprland before 0.57 calls the damping "dampening".
local function spring(name, ms)
    local pull = 6.64 / (ms * pace / 1000)
    hl.curve(name, { type = "spring", mass = 1, stiffness = pull * pull, damping = 2 * pull, dampening = 2 * pull })
end
spring("spring240", 240)
spring("spring280", 280)
spring("spring350", 350)

hl.animation({ leaf = "global", enabled = true, speed = 10 * pace, bezier = "default" })
hl.animation({ leaf = "windows", enabled = true, speed = 3 * pace, bezier = "soft" })
hl.animation({ leaf = "border", enabled = true, speed = 2 * pace, bezier = "linear" })
hl.animation({ leaf = "fade", enabled = true, speed = 3 * pace, bezier = "md3_decel" })
hl.animation({ leaf = "layersIn", enabled = true, speed = 3 * pace, bezier = "md2", style = "fade" })
hl.animation({ leaf = "layersOut", enabled = true, speed = 3 * pace, bezier = "md2", style = "fade" })

{{settings}}