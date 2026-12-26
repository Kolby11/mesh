local id = "32dc39ca-26f0-4462-ad39-4db81714a652"
local other = "7afb597b-436f-48ff-a352-2ab25eb23892"
local properties = "connection.type:802-11-wireless\nipv4.method:auto\nipv4.addresses:\nipv4.gateway:\nipv4.dns:\nipv4.ignore-auto-dns:no\nconnection.metered:unknown\n"
local allowed, writes, fail, unchanged = true, 0, false, false
mesh.service.can_exec = function(program, args)
    eq(program, "nmcli")
    return allowed or args[2] ~= "modify"
end
function on_dbus() return { success = false } end
function on_exec(program, args)
    eq(program, "nmcli")
    if args[5] == "NAME,UUID,TYPE,AUTOCONNECT,ACTIVE" then
        return { success = true, stdout = "Guest:" .. id .. ":802-11-wireless:yes:yes\nGuest:" .. other .. ":vpn:no:no\n" }
    elseif args[8] == "uuid" then
        eq(args[9], id, "read the selected saved profile")
        eq(args[5], "connection.type,ipv4.method,ipv4.addresses,ipv4.gateway,ipv4.dns,ipv4.ignore-auto-dns,connection.metered")
        return { success = true, stdout = properties }
    elseif args[2] == "modify" then
        writes += 1
        eq(#args, 16)
        eq(args[3], "uuid")
        eq(args[4], id)
        if fail then return { success = false, stderr = "permission denied" } end
        if not unchanged then
            properties = "connection.type:802-11-wireless\n"
            for i = 5, 16, 2 do properties ..= args[i] .. ":" .. args[i + 1] .. "\n" end
        end
    end
    return { success = true, stdout = "" }
end
start({})
eq(state.can_configure_ipv4, true)
local count = #execs
for _, uuid in ipairs({ other, "--help", "Guest", id .. "extra" }) do
    payload_value = { uuid = uuid }
    eq(on_command_read_ipv4({}).error, "unavailable")
end
eq(#execs, count, "VPN, names and malformed identifiers are never sent to nmcli")
payload_value = { uuid = id }
local before = on_command_read_ipv4({}).profile
eq(before.method, "auto")
eq(before.metered, "unknown")
local desired = {
    uuid = id, revision = before.revision, method = "manual", addresses = "192.0.2.15/24, 192.0.2.17/32",
    gateway = "192.0.2.1", dns = "192.0.2.3,  198.51.100.4", ignore_auto_dns = true, metered = "yes",
}
for key, invalid in pairs({
    method = { "shared", "disabled" }, addresses = { "", "0.0.0.0/8", "192.0.2.900/24", "192.0.2.4", "192.0.2.4/0", "192.0.2.4/33" },
    gateway = { "01.2.3.4", "256.0.0.0", "192.0.2.1/24", " 192.0.2.1\n" },
    dns = { "1.1.1.1,", "1.1.1.1,1.1.1.1", "::1", "127.0.0.53\n" }, metered = { "true", "--help" },
}) do
    for _, value in ipairs(invalid) do
        payload_value = table.clone(desired)
        payload_value[key] = value
        eq(on_command_set_ipv4({}).error, "invalid_" .. key, value)
    end
end
eq(writes, 0)
payload_value = desired
local applied = on_command_set_ipv4({})
eq(applied.ok, true)
eq(applied.profile.addresses, "192.0.2.15/24,192.0.2.17/32")
eq(applied.profile.gateway, "192.0.2.1")
eq(applied.profile.ignore_auto_dns, true)
eq(applied.profile.dns, "192.0.2.3,198.51.100.4")
eq(applied.profile.metered, "yes")
eq(on_command_set_ipv4({}).error, "changed", "stale drafts do not overwrite newer edits")
eq(writes, 1)
payload_value = table.clone(before)
payload_value.uuid, payload_value.revision = id, applied.profile.revision
fail = true
eq(on_command_set_ipv4({}).error, "write_failed")
fail, unchanged = false, true
eq(on_command_set_ipv4({}).error, "unconfirmed")
unchanged = false
eq(on_command_set_ipv4({}).profile.revision, before.revision, "return to DHCP, learned DNS and automatic metering")
properties = properties:gsub("dns:\n", "dns:192.0.2.3#example.test\n")
eq(on_command_set_ipv4({}).error, "unsupported", "preserve advanced DNS formats")
properties = properties:gsub("connection.type:802%-11%-wireless", "connection.type:vpn")
eq(on_command_set_ipv4({}).error, "unavailable", "recheck type at read time")
allowed = false
on_poll({})
eq(state.can_configure_ipv4, false)
eq(on_command_set_ipv4({}).error, "not_permitted")
eq(writes, 4)
