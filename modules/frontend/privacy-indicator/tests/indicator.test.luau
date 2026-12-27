local test = require("mesh.test")

local function services(microphone, camera)
    return { ["mesh.audio-devices"] = {
        available = true,
        microphone_active = microphone,
        camera_active = camera,
        privacy_indicators = true,
    } }
end

test("the indicator tracks only reported active inputs and announces both once", function(h)
    local ui = h.mount({ services = services(true, false) })
    local status = { class = "capture-status" }
    h.expect(ui:find(status).name).equals("Microphone in use")
    h.expect(ui:find({ class = "capture-icon", hidden = true }).attrs.name).equals("audio-input-microphone")
    h.service("mesh.audio-devices", { camera_active = true })
    h.expect(ui:find(status).name).equals("Microphone and camera in use")
    h.expect(ui:find(status).attrs["aria-live"]).equals("polite")
    h.service("mesh.audio-devices", { microphone_active = false })
    h.expect(ui:find(status).name).equals("Camera in use")
    h.expect(ui:find({ class = "capture-icon", hidden = true }).attrs.name).equals("camera-video")
    h.service("mesh.audio-devices", { camera_active = false })
    h.expect(ui:all(status)).count(0)
    h.expect(ui:calls("mesh.audio-devices")).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("a missing service, an older provider or a hidden indicator leaves no badge", function(h)
    local ui = h.mount({ services = services(nil, nil) })
    h.expect(ui:all({ class = "capture-status" })).count(0)
    h.service("mesh.audio-devices", { camera_active = true, privacy_indicators = false })
    h.expect(ui:all({ class = "capture-status" })).count(0)
    h.service("mesh.audio-devices", { privacy_indicators = true, available = false })
    h.expect(ui:all({ class = "capture-status" })).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("the Slovak status and tooltip identify the same active inputs", function(h)
    local ui = h.mount({ services = services(true, true), settings = { shell = { i18n = { locale = "sk" } } } })
    local badge = ui:find({ class = "capture-status" })
    h.expect(badge.name).equals("Mikrofón a kamera sa používajú")
    h.expect(badge.attrs.title).equals(badge.name)
    h.expect(ui:diagnostics()).count(0)
end)
