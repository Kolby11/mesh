local granted, fail, unchanged, name, calls = false, false, false, "mesh", 0
mesh.service.can_exec = function(program)
    return program == "busctl" and granted
end
function on_exec(program, args)
    if program == "hostname" then return { success = true, stdout = name .. "\n" } end
    if program == "busctl" then
        eq(table.concat(args, "|", 1, 8),
            "--system|--|call|org.freedesktop.hostname1|/org/freedesktop/hostname1|org.freedesktop.hostname1|SetStaticHostname|sb")
        eq(args[10], "true")
        eq(#args, 10)
        calls += 1
        if not fail and not unchanged then name = args[9] end
        return { success = not fail }
    end
    return { success = true, stdout = "" }
end
start({})
eq(state.hostname, "mesh")
eq(state.can_rename, false)
payload_value = { name = "desktop", expected = name }
eq(on_command_set_hostname({}).error, "not_permitted")
eq(calls, 0)
granted = true
start({})
eq(state.can_rename, true)
for _, bad in { "", "-help", "name-", "host.name", "localhost", "hostname\n", "X", "ho št", "a;b", string.rep("a", 64), 1 } do
    payload_value.name = bad
    eq(on_command_set_hostname({}).error, "invalid_name")
end
eq(calls, 0)
payload_value = { name = "desk-42", expected = "stale" }
eq(on_command_set_hostname({}).error, "changed")
eq(calls, 0)
payload_value.expected = name
fail = true
eq(on_command_set_hostname({}).error, "rename_failed")
eq(state.hostname, "mesh")
fail, unchanged = false, true
eq(on_command_set_hostname({}).error, "unconfirmed")
unchanged = false
eq(on_command_set_hostname({}).ok, true)
eq(state.hostname, "desk-42")
eq(on_command_set_hostname({}).ok, true)
eq(calls, 3, "repeating a confirmed request must not write again")
