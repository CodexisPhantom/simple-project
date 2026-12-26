Test("the client takes the greeting", function()
    Expect(MockEvent("hello:greet", { text = "welcome" })):toBe(true)
end)
