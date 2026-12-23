RegisterNetEvent("phone:receive")

AddEventHandler("phone:receive", function(message: Event_receive)
    SendNUIMessage({ from = message.from, text = message.text })
end)

RegisterCommand("phone", function()
    SetNuiPageVisible(true)
    SetNuiFocus(true, true)
    SendNUIMessage({ from = "phone", text = LoadResourceFile("data/contacts.json") })
end)

RegisterNUICallback("send", function(message: Callback_send): boolean
    SetNuiFocus(false, false)
    TriggerServerEvent("phone:send", { to = message.to, text = message.text })
    return true
end)
