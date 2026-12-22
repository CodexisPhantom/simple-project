-- Without this line the client does not take the event from the server.
RegisterNetEvent("$NAME:said")

AddEventHandler("$NAME:said", function(said: Event_said)
    print(`{said.name}: {said.text}`)
end)
