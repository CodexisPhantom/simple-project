# Scripts

Scripts are [Luau](https://luau.org), which runs most Lua 5.4 code
([the differences](../../plan/decisions/0038-luau.md)). Each resource has one state on the server and one on each
client. They share no variables, not even those of a shared script: it runs on both sides, once on each.
All scripts of one side of a resource share their globals:

```lua title="phone/shared/config.lua"
Config = {
    -- Seconds between two messages of a broadcast.
    pause = 5,
}
```

A file runs once, from top to bottom, when the resource starts. What goes on longer is a thread. It runs until
it waits, and everything else has its turn meanwhile:

```lua title="phone/server/main.lua"
CreateThread(function()
    while true do
        Wait(1000)
        if isDirty then
            isDirty = false
            SetResourceKvp("sent", tostring(sent))
        end
    end
end)
```

The handlers of events and commands are threads as well, so they may wait. The handler of an export may not.

**Time.** A resource has 0.5 ms of each tick on the server, by default. What waits costs nothing. A script that
runs longer in one go is stopped, and `pcall` does not catch that
([CPU budget](../../plan/scripting.md#44-cpu-budget)). The time is that of the clock on the wall, so on a
machine that is busy with something else a short script can be stopped too. Only the thread that ran ends, and a
resource that does it five times within a second is stopped as a whole. Do little at a time, and look at the
column `over` of `resmon`.

**Coroutines.** A resource has at most 4,096 of them alive on a server, unless its operator says otherwise
with `sv_max_threads`, and 64 on a client. Each thread and each handler that waits is one. `CreateThread` raises an
error when there is no room. A run of a handler or a timeout that finds none is dropped, and the log of the host
says how many.

**Errors** name the resource, the file and the line, and the way there
([format](../../plan/scripting.md#74-errors-with-resourcefileline-and-a-trace)):

```text
[phone] error: server/main.lua:42: attempt to index nil with 'count'
  server/main.lua:42  in function 'loadContacts'
  server/main.lua:12  in main chunk
```

## Next

- [Events, exports and commands](events.md)
- [Cookbook](cookbook.md)
