-- `panel` opens the page. It has the keyboard and the mouse until it closes.
RegisterCommand("panel", function()
    SetNuiPageVisible(true)
    SetNuiFocus(true, true)
    SendNUIMessage({ title = GetCurrentResourceName() })
end)

-- The page calls this. What it returns is the answer the page gets.
RegisterNUICallback("close", function(pressed: Callback_close): boolean
    SetNuiFocus(false, false)
    SetNuiPageVisible(false)
    TriggerServerEvent("$NAME:closed", { presses = pressed.presses })
    return true
end)
