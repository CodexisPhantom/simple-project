Test("the client shows a notice", function()
    Expect(MockEvent("cookbook:notice", { text = "hello" })):toBe(true)
end)
