Test("the page sends a message", function()
    ExecuteCommand(nil, "phone")
    Expect(MockEvent("send", { to = 1, text = "hello" })):toBe(true)
end)

Test("the page shows what arrives", function()
    Expect(MockEvent("phone:receive", { from = "ann", text = "hello" })):toBe(true)
end)
