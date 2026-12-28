-- Suigin stats writer. Every 10 seconds writes <username>.stats.json into the
-- workspace: {"game": text, "values": {name: number}, "flags": {name: true or
-- false}, "time": text}. Values and flags come from the player's "leaderstats"
-- and "Data" folders, named in lower case with "_" for other characters. A
-- script of yours can add to or replace them by setting
-- _G.SuiginStats = { game = "...", values = {...}, flags = {...} }.
-- It sends nothing anywhere and does not know any particular game.
local Players = game:GetService("Players")
local HttpService = game:GetService("HttpService")

repeat task.wait() until game:IsLoaded() and Players.LocalPlayer
local player = Players.LocalPlayer
local file = player.Name .. ".stats.json"

local function key(name)
    return (string.lower(name):gsub("[^%w]+", "_"))
end

local function gather()
    local values, flags = {}, {}
    for _, folder in ipairs({ "leaderstats", "Data" }) do
        local found = player:FindFirstChild(folder)
        for _, item in ipairs(found and found:GetChildren() or {}) do
            if item:IsA("IntValue") or item:IsA("NumberValue") then
                values[key(item.Name)] = item.Value
            elseif item:IsA("BoolValue") then
                flags[key(item.Name)] = item.Value
            end
        end
    end
    local own = _G.SuiginStats or {}
    for name, value in pairs(own.values or {}) do values[name] = value end
    for name, value in pairs(own.flags or {}) do flags[name] = value end
    -- An empty table would be written as a list.
    values.suigin_writer = 1
    flags.suigin_writer = true
    return {
        game = tostring(own.game or game.PlaceId),
        values = values,
        flags = flags,
        time = os.date("!%Y-%m-%dT%H:%M:%SZ", math.floor(workspace:GetServerTimeNow())),
    }
end

task.spawn(function()
    while true do
        task.wait(10)
        pcall(function() writefile(file, HttpService:JSONEncode(gather())) end)
    end
end)
