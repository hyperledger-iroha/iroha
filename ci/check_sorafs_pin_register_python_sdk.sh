#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="${SORAFS_PIN_REGISTER_PYTHON_SDK_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
PYTHON_OVERRIDE="${SORAFS_PIN_REGISTER_PYTHON_BIN:-}"
VENV_DIR="${SORAFS_PIN_REGISTER_PYTHON_VENV:-${TMPDIR:-/tmp}/iroha-sorafs-pin-register-python-venv}"

export PYTHONDONTWRITEBYTECODE=1

resolve_python_312_bin() {
  if [[ -n "${PYTHON_OVERRIDE}" ]]; then
    printf '%s\n' "${PYTHON_OVERRIDE}"
    return 0
  fi

  local candidate
  for candidate in python3.12 /opt/homebrew/bin/python3.12 /usr/local/bin/python3.12 python3; do
    if command -v "${candidate}" >/dev/null 2>&1; then
      command -v "${candidate}"
      return 0
    fi
    if [[ -x "${candidate}" ]]; then
      printf '%s\n' "${candidate}"
      return 0
    fi
  done

  printf '%s\n' "python3"
}

PYTHON_BIN="$(resolve_python_312_bin)"

create_venv() {
  "${PYTHON_BIN}" -m venv "${VENV_DIR}"
}

recreate_venv() {
  case "${VENV_DIR}" in
    ""|"/"|".")
      echo "error: refusing to recreate unsafe SoraFS Python SDK venv path: ${VENV_DIR}" >&2
      exit 1
      ;;
  esac

  rm -rf "${VENV_DIR}"
  create_venv
}

PYTHON_VERSION="$("${PYTHON_BIN}" -c 'import sys; print(".".join(map(str, sys.version_info[:2])))')"
"${PYTHON_BIN}" --version
case "${PYTHON_VERSION}" in
  3.12) ;;
  *)
    echo "error: SoraFS pin-register Python SDK tests require Python 3.12; got ${PYTHON_VERSION}" >&2
    exit 1
    ;;
esac

if [[ ! -x "${VENV_DIR}/bin/python" ]]; then
  create_venv
fi

VENV_PYTHON_VERSION="$("${VENV_DIR}/bin/python" -c 'import sys; print(".".join(map(str, sys.version_info[:2])))')"
"${VENV_DIR}/bin/python" --version
case "${VENV_PYTHON_VERSION}" in
  3.12) ;;
  *)
    echo "recreating SoraFS pin-register Python SDK venv because it uses Python ${VENV_PYTHON_VERSION}, not 3.12" >&2
    recreate_venv
    VENV_PYTHON_VERSION="$("${VENV_DIR}/bin/python" -c 'import sys; print(".".join(map(str, sys.version_info[:2])))')"
    "${VENV_DIR}/bin/python" --version
    case "${VENV_PYTHON_VERSION}" in
      3.12) ;;
      *)
        echo "error: SoraFS pin-register Python SDK venv must use Python 3.12; got ${VENV_PYTHON_VERSION}" >&2
        exit 1
        ;;
    esac
    ;;
esac

"${VENV_DIR}/bin/python" -m pip install --quiet \
  --require-hashes \
  --only-binary=:all: \
  -r "${ROOT_DIR}/python/iroha_python/requirements-ci.lock"
"${VENV_DIR}/bin/python" -m pip install --quiet --no-deps \
  "${ROOT_DIR}/python/norito_py" \
  "${ROOT_DIR}/python/iroha_torii_client"

(
  VIRTUAL_ENV="$(cd "${VENV_DIR}" && pwd -P)"
  cd "${ROOT_DIR}/python/iroha_native"
  VIRTUAL_ENV="${VIRTUAL_ENV}" IROHA_PYTHON_SKIP_RUNTIME_LINK=1 \
    "${VIRTUAL_ENV}/bin/maturin" develop --locked
)

PYTHONPATH="${ROOT_DIR}/python/iroha_python/src:${ROOT_DIR}/python/norito_py/src:${ROOT_DIR}/python" \
  "${VENV_DIR}/bin/python" -m pytest -q \
  "${ROOT_DIR}/python/iroha_python/tests/client_sorafs_pin_register_test.py"
