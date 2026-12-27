local test = require("mesh.test")

test("the module library requires review before a high-risk install", function(h)
    local service = "mesh.packages"
    local ui = h.mount({
        width = 1200, output = { width = 1320, height = 900 },
        services = { [service] = { operations = {}, modules = {}, active_profile = "fixture" } },
    })
    h.reply(service, "search", { ok = true, packages = {
        { module_id = "@example/weather", latest = "1.2.3", kind = "ui", description = "Weather" },
    } })
    h.reply(service, "plan_install", {
        ok = true, review_id = "verified-plan",
        steps = {{
            module_id = "@example/weather", version = "1.2.3", trust = "community",
            source = { repository = "https://example.org/weather" }, digest = "sample-digest",
            permissions = {{ id = "exec.stdin", required = true, level = "high", description = "Write to a process" }},
        }},
    })
    h.advance(200)
    ui:find({ role = "tab", name = "Modules" }):click()
    h.advance(300)
    ui:find({ role = "button", name = "Search" }):click()
    h.advance(100)
    ui:find({ role = "button", name = "Review @example/weather" }):click()
    h.advance(100)
    h.expect(ui:text()).contains("sample-digest")
    local before = ui:calls(service)
    h.expect(before[#before].method).equals("plan_install")
    h.expect(before[#before].args.source).equals("@example/weather@1.2.3")
    ui:find({ role = "button", name = "Accept high risk and install" }):click()
    h.advance(100)
    local calls = ui:calls(service)
    local request = calls[#calls]
    h.expect(request.method).equals("install")
    h.expect(request.args.allow_high).equals(true)
    h.expect(request.args.allow_elevated).equals(false)
    h.expect(request.args.review_id).equals("verified-plan")
    h.expect(request.args.available_only).equals(true)
    h.expect(request.status).equals("completed")
end)

local function source_panel(h)
    local ui = h.mount({
        width = 1050, output = { width = 1200, height = 900 },
        services = { ["mesh.packages"] = { operations = {}, modules = {}, active_profile = "fixture" } },
    })
    h.advance(200)
    ui:find({ role = "tab", name = "Modules" }):click()
    h.advance(300)
    ui:find({ role = "button", name = "Install from source" }):click()
    h.advance(100)
    return ui
end

test("source review binds every bundle member and its grants to one reviewed request", function(h)
    local ui = source_panel(h)
    local service = "mesh.packages"
    local source = "https://example.org/studio#stable"
    local bundle = { name = "@example/studio", version = "1.2.0", digest = "full-bundle" }
    local function step(id, permissions)
        return {
            module_id = "@example/studio-" .. id, version = "1.0", trust = "community",
            source = { url = "https://example.org/studio" }, revision = "abc123", bundle = bundle,
            digest = "digest-" .. id, permissions = permissions,
        }
    end
    h.reply(service, "plan_install", {
        ok = true, review_id = "two-modules",
        steps = {
            step("panel", {{ id = "shell.surface", required = true, level = "standard" }}),
            step("tools", {{ id = "service.wm.control", required = true, level = "elevated" }}),
        },
    })
    ui:find({ role = "text-input", name = "Local folder or Git URL" }):type(source)
    ui:find({ role = "button", name = "Review" }):click()
    h.advance(150)
    h.expect(ui:text()).contains("full-bundle").contains("digest-panel").contains("digest-tools").contains("abc123").contains("service.wm.control")
    local calls = ui:calls(service)
    h.expect(calls[#calls].method).equals("plan_install")
    h.expect(calls[#calls].args.source).equals(source)
    ui:find({ role = "button", name = "Approve elevated access and install" }):click()
    h.advance(150)
    calls = ui:calls(service)
    local install = calls[#calls]
    h.expect(install.method).equals("install")
    h.expect(install.args.source).equals(source)
    h.expect(install.args.review_id).equals("two-modules")
    h.expect(install.args.allow_high).equals(false)
    h.expect(install.args.allow_elevated).equals(true)
    h.expect(install.args.available_only).equals(true)
    h.expect(ui:diagnostics()).count(0)
end)

test("an incomplete local review cannot authorize an install", function(h)
    local ui = source_panel(h)
    local service = "mesh.packages"
    h.reply(service, "plan_install", { ok = true, steps = {} })
    ui:find({ role = "text-input", name = "Local folder or Git URL" }):type("/tmp/Studio setup")
    ui:find({ role = "button", name = "Review" }):click()
    h.advance(150)
    local calls = ui:calls(service)
    h.expect(calls[#calls].args.source).equals("/tmp/Studio setup")
    h.expect(ui:text()).contains("The review is incomplete")
    h.expect(ui:all({ role = "button", name = "Install" })).count(0)
    ui:find({ role = "button", name = "Browse library" }):click()
    h.advance(100)
    h.expect(ui:find({ role = "text-input", name = "Find modules" }).value).equals("")
end)
