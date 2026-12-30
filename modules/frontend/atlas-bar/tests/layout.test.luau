local test = require("mesh.test")
for _,variant in {"macshell","drift","eidos","anserin","bnsplit","pocket-dots","cyberpunk","rammi","blackbox"} do
    test(variant .. " keeps the profile selector in reach",function(h)
        local ui = h.mount({width=800,props={variant=variant},services={
            ["mesh.media"]={available=true,title="Example",artist="Band",playback_state="playing"},
            ["mesh.wm"]={available=true,active_workspace=3,workspaces={}},
        }})
        h.advance(500)
        for i=1,(variant=="eidos" and 3 or 1) do
            local rect = ui:find({ref="profileButton"}).rect
            h.expect(rect.x >= 0 and rect.x+rect.width <= 800 and rect.width > 0).equals(true)
            if variant=="eidos" then ui:find({class="layouts"}):press("Enter") h.advance(300) end
        end
        h.expect(ui:diagnostics()).count(0)
    end)
end
test("Drift expands over its player and collapses after exit",function(h)
    local ui = h.mount({width=1280,props={variant="drift"}})
    h.advance(400)
    ui:find({class="capsule"}):hover()
    h.advance(400)
    h.expect(ui:find({class="detail"}).visible).equals(true)
    ui:leave()
    h.advance(400)
    h.expect(ui:find({class="capsule"}).rect.width).equals(201)
    h.expect(ui:diagnostics()).count(0)
end)

test("Rammi follows output mute changes at a constant volume", function(h)
    local ui = h.mount({width=1280, props={variant="rammi"}, services={
        ["mesh.audio"]={available=true, percent=51, muted=false},
    }})
    for _, muted in {false, true, false} do
        h.service("mesh.audio", {muted=muted})
        h.advance(300)
        h.expect(ui:find({class="output-glyph"}).attrs.name).equals(muted and "audio-volume-muted" or "audio-volume-medium")
        local button = ui:find({ref="outputMute"})
        h.expect(button.attrs.title).equals(muted and "Unmute" or "Mute")
        button:tap()
    end
    h.expect(ui:diagnostics()).count(0)
end)

for _,variant in {"eidos","pocket-dots"} do
    test(variant .. " notch is centred with an ear on each side",function(h)
        local ui = h.mount({width=1920,props={variant=variant}})
        h.advance(500)
        local capsule = ui:find({class="capsule"}).rect
        local left = ui:find({class="flare-left"}).rect
        local right = ui:find({class="flare-right"}).rect
        h.expect(left.x + left.width).equals(capsule.x)
        h.expect(right.x).equals(capsule.x + capsule.width)
        h.expect(left.y).equals(0)
        h.expect(right.y).equals(0)
        h.expect(math.abs(capsule.x + capsule.width / 2 - 960) <= 1).equals(true)
        h.expect(ui:diagnostics()).count(0)
    end)
end

-- Every visible button and label lies on the bar and shares no pixels with
-- another of its kind; a squeezed button is too thin to hit.
local function expect_apart(h, ui, width, query, least)
    local found = {}
    for _, element in ui:all(query) do
        if element.visible and element.surface == nil and element.rect.width > 0 then found[#found + 1] = element end
    end
    for index, element in found do
        local rect = element.rect
        h.expect(rect.x >= 0 and rect.x + rect.width <= width and rect.width >= least).equals(true)
        for other = index + 1, #found do
            local next_rect = found[other].rect
            local shared = math.min(rect.x + rect.width, next_rect.x + next_rect.width) - math.max(rect.x, next_rect.x)
            h.expect(shared <= 1).equals(true)
        end
    end
    return #found
end

local function expect_reachable(h, ui, width)
    h.expect(expect_apart(h, ui, width, { role = "button" }, 9)).above(2)
    expect_apart(h, ui, width, { tag = "text" }, 1)
end

for _, variant in { "macshell", "drift", "eidos", "anserin", "bnsplit", "pocket-dots", "cyberpunk", "rammi", "blackbox" } do
    test(variant .. " keeps every control apart and on a 380 px bar", function(h)
        local spaces = {}
        for id = 1, 12 do spaces[id] = { id = id, name = tostring(id), windows = 1 } end
        local ui = h.mount({ width = 380, props = { variant = variant }, services = {
            ["mesh.media"] = { available = true, title = "A title far longer than the bar can show", artist = "Band", playback_state = "playing" },
            ["mesh.wm"] = { available = true, active_workspace = 3, workspaces = spaces,
                active_window = { title = "A window title far longer than the bar can show", app_id = "firefox", class = "firefox" } },
            ["mesh.audio"] = { available = true, percent = 100, muted = false },
        } })
        h.advance(500)
        for _ = 1, (variant == "eidos" and 3 or 1) do
            expect_reachable(h, ui, 380)
            if variant == "eidos" then
                ui:find({ class = "layouts" }):press("Enter")
                h.advance(300)
            end
        end
        h.expect(ui:diagnostics()).count(0)
    end)
end
