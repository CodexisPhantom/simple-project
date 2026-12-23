-- `sixm test` runs this file as a script of a client, which nobody else gets.
Test("the client takes what the server says", function()
    Expect(MockEvent("$NAME:said", { name = "server", text = "hello" })):toBe(true)
end)
