-- The host tells each resource when another one starts or stops.
AddEventHandler("onResourceStart", function(other)
    print(`{other.resource} started`)
end)

AddEventHandler("onResourceStop", function(other)
    print(`{other.resource} stopped`)
end)
