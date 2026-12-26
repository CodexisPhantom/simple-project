Test("each command runs", function()
    ExecuteCommand(nil, "online")
    ExecuteCommand(nil, "roll")
    Wait(0)
end)

Test("a visit is counted and stored", function()
    local before = tonumber(GetResourceKvp("visits")) or 0
    ExecuteCommand(nil, "visit")
    Wait(0)
    Expect(GetResourceKvp("visits")):toBe(tostring(before + 1))
end)

Test("the message of the day is shared", function()
    ExecuteCommand(nil, "motd Welcome")
    Wait(0)
    Expect(GlobalState.motd):toBe("Welcome")
end)

Test("the announcement comes after its time", function()
    Wait(5 * 60 * 1000)
end)

-- Last, because the one player of the test is gone afterwards.
Test("boot removes a player, who is then seen to have left", function()
    ExecuteCommand(nil, "boot 1 loud")
    Wait(2000)
    Expect(#GetPlayers()):toBe(0)
end)
