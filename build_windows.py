"""Compatibilidad con el comando de compilación anterior."""
from pathlib import Path
import subprocess

if __name__ == "__main__":
    subprocess.run(["cmd.exe", "/c", "build_windows.cmd"], cwd=Path(__file__).parent, check=True)
