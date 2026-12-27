local test = require("mesh.test")
local NULL = {}

local function setup(decode)
    local work = {}
    mesh = { json = { null = NULL, decode = decode } }
    task = { spawn = function(job) table.insert(work, job) end }
    return require("@mesh/theme-catalog/model"), work
end

local function ticket(result)
    return { await = function() return { result = result } end }
end

test("batched pages resume at a multibyte boundary rather than a speculative offset", function(h)
    local text = string.rep("x", 4095) .. "č" .. string.rep("y", 4200)
    local seen = {}
    local catalog = setup(function(value) return { text = value } end)
    local theme = {
        read_details = function(revision, offset, limit)
            h.expect(revision).equals("R1")
            seen[offset] = true
            if offset == 4096 then return ticket({ ok = false, error = "invalid_offset" }) end
            local finish = math.min(offset + limit, #text)
            if finish == 4096 then finish -= 1 end
            return ticket({
                ok = true, revision = revision, total_bytes = #text,
                data = string.sub(text, offset + 1, finish),
                next_offset = finish == #text and NULL or finish,
            })
        end,
    }
    local full = catalog.read_state(theme, "R1")
    h.expect(full.text == text).truthy()
    h.expect(seen[4095]).truthy()
    h.expect(seen[8191]).truthy()
end)

test("a stale revision discards partial data and reads the new document from byte zero", function(h)
    local catalog = setup(function(value) return { text = value } end)
    local restarted = 0
    local theme = {
        details = { revision = "R2" },
        read_details = function(revision, offset)
            if revision == "R1" then
                if offset == 0 then return ticket({ ok = true, data = "old", next_offset = 3 }) end
                return ticket({ ok = false, error = "stale_revision" })
            end
            if offset == 0 then restarted += 1 end
            return ticket({ ok = true, data = "new", next_offset = NULL })
        end,
    }
    h.expect(catalog.read_state(theme, "R1").text).equals("new")
    h.expect(restarted).equals(1)
end)

test("a response with an invalid cursor never becomes a complete theme", function(h)
    for _, cursor in { -1, 0, 9 } do
        local catalog = setup(function() return { accepted = true } end)
        local requests = 0
        local theme = {
            read_details = function()
                requests += 1
                assert(requests <= 12, "invalid cursor triggered another batch")
                return ticket({ ok = true, data = "bad", next_offset = cursor })
            end,
        }
        h.expect(catalog.read_state(theme, "R1") == nil).truthy()
    end
end)

test("unreadable detail results fail closed and allow a later successful refresh", function(h)
    local catalog, work = setup(function(value)
        if value == "broken" then error("incomplete document") end
        return { themes = { value } }
    end)
    local response = "broken"
    local theme = {
        details = { revision = "R1" }, available = { "blue" },
        read_details = function() return ticket({ ok = true, data = response }) end,
    }
    local callbacks = 0
    local function ready() callbacks += 1 end
    h.expect(catalog.themes(theme, ready) == nil).truthy()
    work[1]()
    h.expect(callbacks).equals(0)
    response = "blue"
    h.expect(catalog.themes(theme, ready) == nil).truthy()
    work[2]()
    h.expect(callbacks).equals(1)
    h.expect(catalog.themes(theme, ready)).equals({ "blue" })
    theme.details.revision = "only tokens changed"
    h.expect(catalog.themes(theme, ready)).equals({ "blue" })
    h.expect(work).count(2)
end)

test("late replies cannot replace a newer catalog after a profile round trip", function(h)
    local catalog, work = setup(function(value) return { themes = { value } } end)
    local theme = {
        theme_id = "blue", mode = "dark", available = { "blue", "amber" },
        details = { revision = "old" },
        read_details = function(revision) return ticket({ ok = true, data = revision }) end,
    }
    local callbacks = 0
    local function ready() callbacks += 1 end
    catalog.themes(theme, ready)
    theme.theme_id, theme.details.revision = "amber", "amber"
    catalog.themes(theme, ready)
    theme.theme_id, theme.details.revision = "blue", "new"
    catalog.themes(theme, ready)
    work[3]()
    work[2]()
    work[1]()
    h.expect(catalog.themes(theme, ready)).equals({ "new" })
    h.expect(callbacks).equals(1)
    theme.available = { "green" }
    h.expect(catalog.themes(theme, ready) == nil).truthy()
end)

test("inline theme data cancels a pending detail read without another callback", function(h)
    local catalog, work = setup(function(value) return { themes = { value } } end)
    local theme = {
        details = { revision = "R1" },
        read_details = function() return ticket({ ok = true, data = "stale" }) end,
    }
    local function unexpected() error("a stale response was published") end
    catalog.themes(theme, unexpected)
    theme.themes = { "inline" }
    h.expect(catalog.themes(theme, unexpected)).equals({ "inline" })
    work[1]()
end)
