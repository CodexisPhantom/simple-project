RegisterNetEvent("tour:start")

AddEventHandler("tour:start", function(tour: Event_start)
    local from = GetPlayerPosition()
    -- Goes on once the guide is there. No other player sees it.
    local guide = CreatePed({ model = Config.model, at = from, heading = 0 })
    for step = 1, tour.steps do
        SetEntityCoords(guide, from + vector.create(0, step * Config.stride, 0))
        Wait(100)
    end
    DeleteEntity(guide)
    TriggerServerEvent("tour:walked", { ped = GetPlayerPed(), steps = tour.steps })
end)
