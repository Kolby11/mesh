local test = require("mesh.test")
test("forecast and current month",function(h)
    local ui = h.mount({width=1280,services={["mesh.weather"]={available=true,location="Bratislava",temperature=26,condition="clear",high=29,low=18,unit="C",is_day=true,hourly={{time=h.now(),condition="clear",temperature=26},{time=h.now()+3600,condition="cloudy",temperature=27},{time=h.now()+7200,condition="clear",temperature=28},{time=h.now()+10800,condition="clear",temperature=25}}}}})
    h.advance(350)
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:text()).contains("Bratislava")
    h.expect(ui:all({class="today"})).count(1)
end)

local WEATHER = {available=true,location="Bratislava",temperature=5,condition="rain",high=7,low=5,unit="C",is_day=true,hourly={}}

local function within(inner, outer)
    return inner.y >= outer.y and inner.y + inner.height <= outer.y + outer.height
end

for _, mountain in {false, true} do
    test((mountain and "compact" or "full") .. " tiles hold every line of their content", function(h)
        local ui = h.mount({width=1280,props={mountain=mountain},services={["mesh.weather"]=WEATHER}})
        h.advance(350)
        local tiles = ui:all({class="tile"})
        h.expect(tiles).count(2)
        local weather, calendar = tiles[1].rect, tiles[2].rect
        for _, class in {"city","degrees","description"} do
            for _, line in ui:all({class=class}) do
                h.expect(within(line.rect, weather)).truthy()
            end
        end
        local weeks = ui:all({class="week"})
        h.expect(#weeks).above(4)
        for _, week in weeks do
            h.expect(within(week.rect, calendar)).truthy()
        end
        h.expect(ui:diagnostics()).count(0)
    end)
end

test("the month grid starts on the preferred weekday with local day alignment", function(h)
    local ui = h.mount({ width = 1280, settings = { shell = { i18n = { locale = "sk", first_day = "sunday" } } } })
    h.advance(400)
    local names = ui:all({ class = "caption" })
    h.expect(names[1].text).equals("n")
    h.expect(names[2].text).equals("p")
    local today = ui:find({ class = "today" }).rect
    local column = names[os.date("*t", h.now()).wday].rect
    h.expect(math.abs(today.x + today.width / 2 - column.x - column.width / 2)).below(2)
    h.expect(ui:diagnostics()).count(0)
end)
