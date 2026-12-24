task = { cancel = noop, delay = function() return {} end }
preset = "hdredid"
mesh.socket_stream = function() return false end
on_exec = function(program, args)
    if program == "sh" then return { success = true, stdout = "sig" } end
    if args[1] == "monitors" then
        return { success = true, stdout = { { name = "DP-1", description = "A", width = 100, height = 100, refreshRate = 60, scale = 1, x = 0, y = 0, colorManagementPreset = preset } } }
    end
    if args[1] == "eval" then last_eval = args[2] end
    return { success = true, stdout = "ok" }
end
local me = { storage = {} }
local function cm() return last_eval and last_eval:match('cm = "(%w+)"') end
start(me)
local function scale() last_eval = nil; payload_value = { name = "DP-1", scale = 2 }; assert(on_command_set_scale(me).ok); return cm() end
local function hdr(on) last_eval = nil; payload_value = { name = "DP-1", enabled = on }; on_command_set_hdr(me); return cm() end
eq(scale(), "hdredid"); eq(hdr(true), "hdredid"); eq(hdr(false), "auto")
for _, name in ipairs({ "wide", "srgb", "dcip3", "auto" }) do
    preset = name; on_poll(me)
    eq(scale(), name); eq(hdr(false), name); eq(hdr(true), "hdr")
end
preset = ""; on_poll(me); eq(scale(), "auto")
-- restoring only a saved scale leaves HDR on
preset = "hdredid"; last_eval = nil
start({ storage = { ["scale:DP-1"] = 2 } })
eq(cm(), "hdredid")
