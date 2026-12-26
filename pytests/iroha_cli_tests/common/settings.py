"""
This module loads environment variables and sets up important paths
for tests.
"""

import os
import tomllib
from urllib.parse import urlsplit

from dotenv import load_dotenv

load_dotenv()

BASE_DIR = os.path.dirname(
    os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
)
ROOT_DIR = os.environ.get("IROHA_CLI_DIR", BASE_DIR)

TMP_DIR = os.environ["TMP_DIR"]
IROHA_CLI_CONFIG = os.path.join(TMP_DIR, os.environ["IROHA_CLI_CONFIG"])
IROHA_CLI_BINARY = os.path.join(TMP_DIR, os.environ["IROHA_CLI_BINARY"])
PEER_CONFIGS_PATH = os.path.join(TMP_DIR, "peer_configs")
ISI_PATH = os.path.join(TMP_DIR, "isi")

# The launcher can move all four peers when the requested ports are busy.
with open(IROHA_CLI_CONFIG, "rb") as client_file:
    primary = urlsplit(tomllib.load(client_file)["torii_url"])
PORT_MIN = int(os.getenv("TORII_API_PORT_MIN", primary.port or 8080))
PORT_MAX = int(os.getenv("TORII_API_PORT_MAX", PORT_MIN + 3))
