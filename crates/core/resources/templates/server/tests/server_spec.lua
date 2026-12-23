-- `sixm test` runs this file. It is not in resource.toml, so no server runs it and no player gets it.
Test("the command counts", function()
    local before = exports["$NAME"]:count()
    ExecuteCommand(nil, "count")
    -- The command runs in the next tick.
    Wait(0)
    Expect(exports["$NAME"]:count()):toBe(before + 1)
    Expect(GetResourceKvp("count")):toBe(tostring(before + 1))
end)
