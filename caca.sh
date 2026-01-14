curl -X POST http://localhost:3000/multiplayer/rooms \
  -H "Authorization: Bearer eyJ0eXAiOiJKV1QiLCJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIiwibmFtZSI6Ik1hdGhpYXMgRHVyYXQiLCJ0eXBlIjoiZ29vZ2xlIiwiZXhwIjoxNzY4NDMxMDk4LCJpYXQiOjE3Njg0Mjc0OTh9.GDAjtFeD30uGm1NsqSJgkoK-sc-ozcYA9X7jP6U5obM" \
  -H "Content-Type: application/json" \
  -d '{
    "name": "My Room",
    "maxPlayers": 4,
    "gameMode": "FREE_FOR_ALL"
  }'