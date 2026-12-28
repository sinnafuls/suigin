-- Suigin heartbeat. Every 3 seconds, while the client is in a place and shows
-- no connection error, writes <username>.heartbeat.json into the workspace with
-- the server's time. It sends nothing anywhere. writefile may be caught half
-- written; Suigin skips what it cannot read.
local Players = game:GetService("Players")
local GuiService = game:GetService("GuiService")

repeat task.wait() until game:IsLoaded() and Players.LocalPlayer
local player = Players.LocalPlayer
local file = player.Name .. ".heartbeat.json"

local lost = Enum.ConnectionError.DisconnectErrors.Value
local other = Enum.ConnectionError.PlacelaunchOtherError.Value
local stopped = { [1] = true, [769] = true, [772] = true, [773] = true }

task.spawn(function()
    while true do
        task.wait(3)
        local ok, code = pcall(function() return GuiService:GetErrorCode().Value end)
        if ok and (stopped[code] or (code >= lost and code < other)) then
            return
        end
        local character = player.Character
        if game.PlaceId ~= 0 or (character and character:FindFirstChildOfClass("Humanoid")) then
            pcall(function()
                local now = os.date("!%Y-%m-%dT%H:%M:%SZ", math.floor(workspace:GetServerTimeNow()))
                writefile(file, string.format('{"playerName":"%s","time":"%s"}', player.Name, now))
            end)
        end
    end
end)
