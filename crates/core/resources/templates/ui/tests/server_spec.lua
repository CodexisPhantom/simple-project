-- `sixm test` runs this file. It is not in resource.toml, so no server runs it and no player gets it.
Test("the server hears of a closed panel", function()
    Expect(MockEvent("$NAME:closed", { presses = 3 })):toBe(true)
end)

Test("a client cannot make up a number", function()
    local value, why = MockEvent("$NAME:closed", { presses = -1 })
    Expect(value):toBe(nil)
    ExpectType(why, "string")
end)
