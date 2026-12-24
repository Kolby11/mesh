-- A title cut inside a multi-byte character froze the task list.
start({ storage = {} })
payload_value = { title = string.rep("a", 299) .. string.rep("č", 5) }
assert(on_command_add({ storage = {} }).ok, "a long title is accepted")
check_utf8(state)
eq(state.tasks[1].title, string.rep("a", 299), "the cut falls between characters")
payload_value = { title = string.rep("č", 10) }
assert(on_command_add({ storage = {} }).ok)
eq(state.tasks[#state.tasks].title, string.rep("č", 10))
