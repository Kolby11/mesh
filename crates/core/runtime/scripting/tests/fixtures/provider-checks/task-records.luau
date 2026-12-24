-- Provider check: runs after the shared host mocks and the provider in one
-- chunk.
local storage = { tasks = {
    { id = "7", title = "seven" },
    { id = "7", title = "also seven" },
    { title = "none" },
} }
start({ storage = storage })
payload_value = { title = "new", due = "2026-02-29" }
assert(on_command_add({ storage = storage }).ok)
local ids = {}
for _, task in state.tasks do
    assert(not ids[task.id], "every task has its own id")
    ids[task.id] = true
end
eq(#state.tasks, 4)
eq(state.tasks[1].id, "7", "a saved id is kept")
eq(state.tasks[4].due, "", "a day the month lacks is no due date")
payload_value = { id = "7", due = "2028-02-29" }
assert(on_command_set_due({ storage = storage }).ok)
eq(state.tasks[1].due, "2028-02-29")
payload_value = { id = "7" }
assert(on_command_remove({ storage = storage }).ok)
eq(#state.tasks, 3, "removing one task leaves the others")
