-- `sixm test` runs this file as a script of a client, which nobody else gets. MockEvent is the page.
Test("the panel opens and closes", function()
    ExecuteCommand(nil, "panel")
    Expect(MockEvent("close", { presses = 3 })):toBe(true)
end)

Test("the script gets what the manifest declares and nothing else", function()
    local value, why = MockEvent("close", { presses = "many" })
    Expect(value):toBe(nil)
    Expect(why):toBe("invalid_payload")
end)
