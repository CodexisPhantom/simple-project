RegisterNetEvent("echo:ping")
AddEventHandler("echo:ping", function(ping, source)
    TriggerClientEvent("echo:pong", source, { number = ping.number })
end)
