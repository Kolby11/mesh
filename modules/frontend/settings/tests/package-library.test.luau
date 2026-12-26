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
