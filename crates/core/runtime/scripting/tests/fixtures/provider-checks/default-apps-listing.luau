-- The listing prints each path once, then the first value of each key.
local listing = table.concat({
    "/home/u/.local/share/applications/fox.desktop",
    "Type=Application", "Name=My Fox", "Exec=1", "Icon=fox", "MimeType=text/html;x-scheme-handler/http;",
    "/usr/share/applications/fox.desktop",
    "Type=Application", "Name=System Fox", "Exec=1", "MimeType=x-scheme-handler/http;",
    "/usr/share/applications/term.desktop",
    "Type=Application", "Name=Term", "Exec=1", "Categories=TerminalEmulator;",
    "/usr/share/applications/broken.desktop",
    "Type=Application", "Name=No command", "MimeType=x-scheme-handler/http;",
}, "\n")
on_exec = function(program, args)
    if program == "sh" then return { success = true, stdout = listing } end
    return { success = true, stdout = args[3] == "x-scheme-handler/http" and "fox.desktop\n" or "" }
end
start({})
local by_id = {}
for _, category in state.categories do by_id[category.id] = category end
eq(#by_id.browser.candidates, 1, "an entry without a command is not offered")
eq(by_id.browser.candidates[1].name, "My Fox", "the user's entry hides the system one")
eq(by_id.browser.current, "fox")
eq(by_id.terminal.candidates[1].id, "term")
local script = execs[1]
assert(script:find("TerminalEmulator", 1, true) and not script:find("*", 1, true), "the listing is filtered in the script")
