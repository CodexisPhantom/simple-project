Test("the server takes the answer of a player", function()
    Expect(MockEvent("hello:answer", { text = "hello, server" })):toBe(true)
end)

Test("greet runs", function()
    ExecuteCommand(nil, "greet welcome")
    -- The command runs in the next tick, and its error would fail this test.
    Wait(0)
end)
