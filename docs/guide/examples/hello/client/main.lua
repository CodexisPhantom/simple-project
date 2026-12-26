RegisterNetEvent("hello:greet")

AddEventHandler("hello:greet", function(greeting: Event_greet)
    print(`the server says: {greeting.text}`)
    TriggerServerEvent("hello:answer", { text = "hello, server" })
end)
