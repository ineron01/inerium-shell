-- Keybindings configurationwiki https://wiki.hypr.land/Configuring/Binds/

local mainMod = "SUPER"
local launchPrefix = "uwsm app -- "

local function digitCode(d)
    return "code:" .. (d == 0 and 19 or (9 + d))
end

-----------------------------------
---- 1. SYSTEM MENUS & POPUPS ----
-----------------------------------

-- Application launcher (Rofi drun)
hl.bind(mainMod .. " + Space", hl.dsp.exec_cmd("inerium-ctl toggle-rofi drun"), { description = "Toggle application launcher" })

-- Window switcher
hl.bind(mainMod .. " + Tab", hl.dsp.exec_cmd("inerium-ctl toggle-rofi window"), { description = "Toggle window switcher" })

-- Control Center
hl.bind(mainMod .. " + A", hl.dsp.exec_cmd("inerium-popup control"), { description = "Toggle control center" })

-- Clipboard manager
hl.bind(mainMod .. " + V", hl.dsp.exec_cmd(launchPrefix .. "inerium-clipboard"), { description = "Open clipboard history" })
hl.bind(mainMod .. " + SHIFT + V", hl.dsp.exec_cmd(launchPrefix .. "inerium-clipboard --images"), { description = "Open clipboard image history" })

-- Session lock & power menu
hl.bind(mainMod .. " + L", hl.dsp.exec_cmd("hyprlock || loginctl lock-session"), { description = "Lock session" })
hl.bind(mainMod .. " + ALT + C", hl.dsp.exec_cmd("inerium-popup power"), { description = "Open power menu" })
hl.bind("XF86PowerOff", hl.dsp.exec_cmd("inerium-popup power"), { description = "Open power menu" })

-------------------------------
---- 2. WINDOW MANAGEMENT ----
-------------------------------

hl.bind(mainMod .. " + Escape",      hl.dsp.exec_cmd("hyprctl kill"), { description = "Pick and kill window" })
hl.bind(mainMod .. " + Q",           hl.dsp.window.close(), { description = "Close active window" })
hl.bind(mainMod .. " + SHIFT + Q",   hl.dsp.window.kill(), { description = "Force kill active window" })
hl.bind(mainMod .. " + ALT + Space", hl.dsp.window.float({ action = "toggle" }), { description = "Toggle floating mode" })
hl.bind(mainMod .. " + D",           hl.dsp.window.fullscreen({ mode = 1 }), { description = "Toggle maximize window" })
hl.bind(mainMod .. " + F",           hl.dsp.window.fullscreen(), { description = "Toggle fullscreen" })
hl.bind(mainMod .. " + J",           hl.dsp.layout("togglesplit"), { description = "Toggle dwindle split orientation" })

-- Focus navigation
hl.bind(mainMod .. " + Left",  hl.dsp.focus({ direction = "left" }), { description = "Focus window left" })
hl.bind(mainMod .. " + Right", hl.dsp.focus({ direction = "right" }), { description = "Focus window right" })
hl.bind(mainMod .. " + Up",    hl.dsp.focus({ direction = "up" }), { description = "Focus window up" })
hl.bind(mainMod .. " + Down",  hl.dsp.focus({ direction = "down" }), { description = "Focus window down" })
hl.bind("ALT + Tab",           hl.dsp.window.cycle_next(), { description = "Cycle to next window" })

-- Window movement
hl.bind(mainMod .. " + SHIFT + Up",                   hl.dsp.window.move({ direction = "u" }), { description = "Move window up" })
hl.bind(mainMod .. " + SHIFT + Right",                hl.dsp.window.move({ direction = "r" }), { description = "Move window right" })
hl.bind(mainMod .. " + SHIFT + Left",                 hl.dsp.window.move({ direction = "l" }), { description = "Move window left" })
hl.bind(mainMod .. " + SHIFT + Down",                 hl.dsp.window.move({ direction = "d" }), { description = "Move window down" })
hl.bind(mainMod .. " + SHIFT + mouse_up",             hl.dsp.window.move({ monitor   = "-1" }), { description = "Move window to previous monitor" })
hl.bind(mainMod .. " + SHIFT + mouse_down",           hl.dsp.window.move({ monitor   = "+1" }), { description = "Move window to next monitor" })
hl.bind(mainMod .. " + CONTROL + SHIFT + Right",      hl.dsp.window.move({ workspace = "m+1" }), { description = "Move window to next workspace" })
hl.bind(mainMod .. " + CONTROL + SHIFT + Left",       hl.dsp.window.move({ workspace = "m-1" }), { description = "Move window to previous workspace" })
hl.bind(mainMod .. " + CONTROL + SHIFT + mouse_up",   hl.dsp.window.move({ workspace = "m-1" }), { description = "Move window to previous workspace" })
hl.bind(mainMod .. " + CONTROL + SHIFT + mouse_down", hl.dsp.window.move({ workspace = "m+1" }), { description = "Move window to next workspace" })

-- Mouse window drag & resize
hl.bind(mainMod .. " + mouse:272", hl.dsp.window.drag(), { description = "Drag window with mouse" })
hl.bind(mainMod .. " + mouse:273", hl.dsp.window.resize(), { description = "Resize window with mouse" })

------------------------------
---- 3. DEFAULT APPS --------
------------------------------

hl.bind(mainMod .. " + Return",     hl.dsp.exec_cmd(launchPrefix .. TERMINAL), { description = "Launch terminal" })
hl.bind(mainMod .. " + E",          hl.dsp.exec_cmd(launchPrefix .. FILE_MANAGER), { description = "Launch file manager" })
hl.bind(mainMod .. " + T",          hl.dsp.exec_cmd(launchPrefix .. EDITOR), { description = "Launch editor" })
hl.bind(mainMod .. " + C",          hl.dsp.exec_cmd(launchPrefix .. CALCULATOR), { description = "Launch calculator" })
hl.bind("XF86Calculator",           hl.dsp.exec_cmd(launchPrefix .. CALCULATOR), { description = "Launch calculator" })
hl.bind(mainMod .. " + W",          hl.dsp.exec_cmd(launchPrefix .. BROWSER), { description = "Launch web browser" })
hl.bind("CONTROL + SHIFT + Escape", hl.dsp.exec_cmd(launchPrefix .. TERMINAL .. " -e btop"), { description = "Launch system monitor (btop)" })

---------------------------------------
---- 4. WORKSPACES & MONITORS --------
---------------------------------------

-- Direct switch to workspaces 1-9
for i = 1, 9 do
    local digit = digitCode(i)
    hl.bind(mainMod .. " + " .. digit, hl.dsp.focus({ workspace = i }), { description = "Switch to workspace " .. i })
    hl.bind(mainMod .. " + SHIFT + " .. digit, hl.dsp.window.move({ workspace = i }), { description = "Move window to workspace " .. i })
    hl.bind(mainMod .. " + ALT + " .. digit, hl.dsp.window.move({ workspace = i, follow = false }), { description = "Move window silently to workspace " .. i })
end

-- Focus monitors by index with SUPER + CONTROL + 1..3
for i = 1, 3 do
    hl.bind(mainMod .. " + CONTROL + " .. digitCode(i), hl.dsp.focus({ monitor = tostring(i - 1) }), { description = "Focus monitor " .. i })
end

-- Relative workspace navigation
hl.bind(mainMod .. " + CONTROL + Right",       hl.dsp.focus({ workspace = "m+1" }), { description = "Switch to next workspace" })
hl.bind(mainMod .. " + CONTROL + Left",        hl.dsp.focus({ workspace = "m-1" }), { description = "Switch to previous workspace" })
hl.bind(mainMod .. " + CONTROL + Down",        hl.dsp.focus({ workspace = "emptym" }), { description = "Switch to empty workspace" })
hl.bind(mainMod .. " + mouse_down",           hl.dsp.focus({ workspace = "m-1" }), { description = "Switch to previous workspace" })
hl.bind(mainMod .. " + mouse_up",             hl.dsp.focus({ workspace = "m+1" }), { description = "Switch to next workspace" })
hl.bind(mainMod .. " + CONTROL + mouse_up",   hl.dsp.focus({ workspace = "m-1" }), { description = "Switch to previous workspace" })
hl.bind(mainMod .. " + CONTROL + mouse_down", hl.dsp.focus({ workspace = "m+1" }), { description = "Switch to next workspace" })

-- Special workspace (scratchpad)
hl.bind(mainMod .. " + SHIFT + S", hl.dsp.window.move({ workspace = "special" }), { description = "Move window to scratchpad" })
hl.bind(mainMod .. " + S",         hl.dsp.workspace.toggle_special(), { description = "Toggle scratchpad workspace" })

---------------------------------------------
---- 5. HARDWARE CONTROLS (AUDIO/DISPLAY) ---
---------------------------------------------

-- Audio Volume & Mute (SwayOSD)
hl.bind("XF86AudioRaiseVolume", hl.dsp.exec_cmd("swayosd-client --output-volume raise"), { locked = true, repeating = true, description = "Raise audio volume" })
hl.bind("XF86AudioLowerVolume", hl.dsp.exec_cmd("swayosd-client --output-volume lower"), { locked = true, repeating = true, description = "Lower audio volume" })
hl.bind("XF86AudioMute",        hl.dsp.exec_cmd("swayosd-client --output-volume mute-toggle"), { locked = true, description = "Toggle audio mute" })
hl.bind("XF86AudioMicMute",     hl.dsp.exec_cmd("swayosd-client --input-volume mute-toggle"),  { locked = true, description = "Toggle microphone mute" })

-- Media Player Controls
hl.bind("XF86AudioPlay",  hl.dsp.exec_cmd("playerctl play-pause"), { locked = true, description = "Play or pause media" })
hl.bind("XF86AudioPause", hl.dsp.exec_cmd("playerctl play-pause"), { locked = true, description = "Pause or play media" })
hl.bind("XF86AudioNext",  hl.dsp.exec_cmd("playerctl next"),       { locked = true, description = "Next media track" })
hl.bind("XF86AudioPrev",  hl.dsp.exec_cmd("playerctl previous"),   { locked = true, description = "Previous media track" })

-- Display Brightness (SwayOSD)
hl.bind("XF86MonBrightnessUp",   hl.dsp.exec_cmd("swayosd-client --brightness raise"), { locked = true, repeating = true, description = "Increase display brightness" })
hl.bind("XF86MonBrightnessDown", hl.dsp.exec_cmd("swayosd-client --brightness lower"), { locked = true, repeating = true, description = "Decrease display brightness" })

-----------------------------------
---- 6. UTILITIES & SCREENSHOTS ---
-----------------------------------

-- Color picker
hl.bind(mainMod .. " + P", hl.dsp.exec_cmd("hyprpicker -a -n"), { description = "Pick screen color" })

-- Screenshots (hypr-screenshot)
hl.bind("Print",         hl.dsp.exec_cmd(launchPrefix .. "hypr-screenshot area"), { description = "Capture area screenshot" })
hl.bind("SHIFT + Print", hl.dsp.exec_cmd(launchPrefix .. "hypr-screenshot fullscreen"), { description = "Capture fullscreen screenshot" })

-- Zoom
local function zoomfunction(value)
    local zoomvalue = hl.get_config("cursor:zoom_factor") or 1.0
    local new_val = math.max(1.0, math.min(3.0, zoomvalue + value))
    hl.config({ cursor = { zoom_factor = new_val } })
end
hl.bind(mainMod .. " + Minus",   function() zoomfunction(-0.3) end, { repeating = true, description = "Zoom out cursor" })
hl.bind(mainMod .. " + Plus",    function() zoomfunction(0.3) end,  { repeating = true, description = "Zoom in cursor" })
hl.bind(mainMod .. " + code:82", function() zoomfunction(-0.3) end, { repeating = true, description = "Zoom out cursor (numpad)" })
hl.bind(mainMod .. " + code:86", function() zoomfunction(0.3) end,  { repeating = true, description = "Zoom in cursor (numpad)" })
