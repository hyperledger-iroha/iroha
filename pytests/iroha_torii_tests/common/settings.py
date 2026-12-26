import os
from dotenv import load_dotenv
import toml

load_dotenv()

BASE_DIR = os.path.dirname(
    os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
)
# Use the endpoint actually selected by deploy_localnet.sh for this run.
CONFIG_DIR = os.path.join(
    os.environ.get("TMP_DIR", os.path.join(BASE_DIR, "defaults")), "client.toml"
)

with open(CONFIG_DIR, "r") as file:
    config = toml.load(file)
BASE_URL = config["torii_url"].rstrip("/")
