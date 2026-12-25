@echo off
REM Run Muse Connect without building an EXE (Python required)
cd /d %~dp0
python bridge_agent.py || (echo. & echo Python not found. Install from python.org and tick "Add python.exe to PATH". & pause)
