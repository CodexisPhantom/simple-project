RegisterNetEvent("cookbook:notice")

AddEventHandler("cookbook:notice", function(notice: Event_notice)
    print(notice.text)
end)
