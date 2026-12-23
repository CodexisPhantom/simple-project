-- `sixm test` runs this file. It is not in resource.toml, so no server runs it and no player gets it.
Test("say goes to everybody", function()
    ExecuteCommand(nil, "say hello")
    -- The command runs in the next tick, and its error would fail this test.
    Wait(0)
end)
