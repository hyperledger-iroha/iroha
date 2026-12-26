---
lang: ar
direction: rtl
source: README.md
status: complete
translator: ai-assisted
source_hash: 5a5abad023dd446aca850dd9ac4560f267c27374bb718fb7ab209cea67b30be1
source_last_modified: "2026-05-05T15:01:13+02:00"
translation_last_reviewed: 2026-12-25
---

<div dir="rtl">

# Hyperledger Iroha

[![الترخيص](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](https://opensource.org/licenses/Apache-2.0)

Hyperledger Iroha منصّة بلوك تشين حتمية للنشر المُصرَّح به والكونسورسيوم. توفّر إدارة الحسابات والأصول، والصلاحيات على السلسلة، والعقود الذكية عبر Iroha Virtual Machine (IVM).

> تُتابَع حالة الـworkspace والتغييرات الأخيرة في [`status.md`](./status.md).

## مسارات الإصدار

يوفّر هذا المستودع مسارَي نشر من الشيفرة نفسها:

- **Iroha 2**: شبكات مُصرَّح بها/كونسورسيوم مُستضافة ذاتيًا.
- **Iroha 3 (SORA Nexus)**: مسار النشر الموجَّه إلى Nexus باستخدام الـcore crates نفسها.

يشترك المساران في المكوّنات الأساسية نفسها، ومنها تسلسل Norito، وإجماع Sumeragi، وسلسلة أدوات Kotodama -> IVM.

## تنظيم المستودع

- [`crates/`](./crates): الـcrates الأساسية بلغة Rust (`iroha`، `irohad`، `iroha_cli`، `iroha_core`، `ivm`، `norito` وغيرها).
- [`integration_tests/`](./integration_tests): اختبارات التكامل/الشبكة بين المكوّنات.
- [`IrohaSwift/`](./IrohaSwift): حزمة SDK الخاصة بـSwift.
- [`java/iroha_android/`](./java/iroha_android): حزمة SDK الخاصة بـAndroid.
- [`docs/`](./docs): توثيق المستخدم والمشغّل والمطوّر.

## البدء السريع

### المتطلبات

- [Rust stable](https://www.rust-lang.org/tools/install)
- اختياري: Docker وDocker Compose لتشغيل عدة peers محليًا

### البناء والاختبار (الـworkspace)

```bash
cargo test
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

ملاحظات:

- أمر `cargo test` وحده من جذر المستودع يشغّل كل عضو في الـworkspace. ويبقى `cargo test --workspace` في الأمثلة حين يكون أمر الـworkspace الكامل صراحةً أوضح. استخدم `cargo test -p <crate>` لاختبار crate واحدة.
- بناء الـworkspace الكامل قد يستغرق نحو 20 دقيقة.
- اختبارات الـworkspace الكاملة قد تستغرق ساعات.
- الـworkspace يستهدف `std` (بناءات WASM/no-std غير مدعومة).
- أدوات الواجهة والوسائط الأثقل محليًا هي features صريحة في البناءات الافتراضية: `cargo run -p mochi-ui --features gui` لواجهة egui لسطح المكتب، و`cargo run -p iroha_cli --features offline-visual-codecs -- ...` لأوامر Petal visual-codec. ووكيل QUIC المحلي لمتصفح/SDK الخاص بـSoraFS متاح عبر `cargo build -p sorafs_orchestrator --features local-quic-proxy`.

### أوامر اختبار موجَّهة

```bash
cargo test -p <crate>
cargo test -p <crate> <test_name> -- --nocapture
```

### أوامر اختبار الـSDK

```bash
cd IrohaSwift
swift test
```

```bash
cd java/iroha_android
JAVA_HOME=$(/usr/libexec/java_home -v 21) \
ANDROID_HOME=~/Library/Android/sdk \
ANDROID_SDK_ROOT=~/Library/Android/sdk \
./gradlew test
```

## تشغيل شبكة محلية

شغّل شبكة Docker Compose المرفقة:

```bash
docker compose -f defaults/docker-compose.yml up
```

استخدم الـCLI مع إعدادات العميل الافتراضية:

```bash
cargo run --bin iroha -- --config ./defaults/client.toml --help
```

لخطوات النشر الأصلي الخاصة بالـdaemon، راجع [`crates/irohad/README.md`](./crates/irohad/README.md).

## الـAPI والمراقبة

يعرض Torii واجهتي Norito وJSON. نقاط النهاية الشائعة للمشغّل:

- `GET /status`
- `GET /metrics`
- `GET /v1/parameters`
- `GET /v1/events/sse`

راجع المرجع الكامل لنقاط النهاية في:

- [`docs/source/telemetry.md`](./docs/source/telemetry.md)
- [`docs/portal/docs/reference/README.md`](./docs/portal/docs/reference/README.md)

لتطبيقات العقود، يعرض Torii الآن مسارَي نشر: عقد واحد أو حزمة. والمسار العام المدعوم هو:

- `iroha contract app build|plan|deploy|resume` لحزم `iroha.app.toml`
- `POST /v1/contracts/deploy-bundle` لنشر الحزم المُجمَّعة (`?dry_run=true` لتخطيط حتمي)
- `GET /v1/contracts/deploy-bundles/{bundle_digest}` لاستعلام الإيصال/الحالة
- `POST /v1/contracts/deploy` لمسار العقد الواحد، منفَّذًا عبر المخطِّط/المنفِّذ نفسه كحزمة بعقد واحد
- `POST /v1/contracts/view/batch` لاستعلامات قراءة فقط مجمَّعة في طلب واحد

وبخصوص وضع Torii الآمن للعموم، تبقى مسارات نشر/استدعاء/عرض/حالة العقود عامة، أما الأسطح الأعلى خطرًا الخاصة بالتطبيقات فاختيارية:

- `torii.webhooks_enabled = false` افتراضيًا
- `torii.zk_attachments_enabled = false` افتراضيًا
- `torii.deploy_rate_per_origin_per_sec = 4` مع `torii.deploy_burst_per_origin = 8` هي أساس النشر العام
- تجميعات المتداول/التطبيقات مثل `/v1/contracts/rollups/swaps/fills` و`/v1/contracts/rollups/trader/account` تبقى أسطحًا خاصة بالتطبيقات وليست جزءًا من الأساس الآمن للعموم
- فعّلها صراحةً عندما يُقصد أن تعرض العقدة ميزات تلك التطبيقات

## تكامل Codex

يتضمّن هذا المستودع أسطح شبكة SORA الحيّة الموجَّهة إلى Codex:

- [`plugins/iroha/`](./plugins/iroha): تطبيق/إضافة Codex قابلة للتثبيت مع إعداد Taira MCP المدمج.
- [`skills/sora-taira-testnet/`](./skills/sora-taira-testnet): مهارة Codex مستقلة لسير عمل شبكة اختبار Taira الحيّة.
- [`skills/sora-minamoto-mainnet/`](./skills/sora-minamoto-mainnet): مهارة Codex مستقلة لسير عمل شبكة Minamoto الرئيسية الحيّة.

ثبّت مهارة مستقلة من نسخة GitHub لهذا المستودع بالأمر:

```bash
python3 "${CODEX_HOME:-$HOME/.codex}"/skills/.system/skill-installer/scripts/install-skill-from-github.py \
  --repo <owner>/<repo> \
  --path skills/sora-taira-testnet

python3 "${CODEX_HOME:-$HOME/.codex}"/skills/.system/skill-installer/scripts/install-skill-from-github.py \
  --repo <owner>/<repo> \
  --path skills/sora-minamoto-mainnet
```

أعد تشغيل Codex بعد التثبيت ليظهر ملف المهارة المختار في تبويب Skills.

وإذا كنت تُشغّل نشر Taira العام نفسه، فأنشئ إعدادات كل مُدقِّق من `configs/soranexus/taira/validator_roster.example.toml` و`configs/soranexus/taira/validator_secrets.example.toml` باستخدام `python3 scripts/render_taira_validator_bundle.py --roster ... --secrets ... --output-dir ...` بدلًا من نسخ `config.toml` الخاص بالـpeer-1 يدويًا. قالب الأسرار يحمل الآن أيضًا صلاحية onboarding/faucet المشتركة ومواد هوية البث، لذا يبقى إعداد Taira الموجود في المستودع قالبًا لا ملف تشغيل يحمل أسرارًا.

## الـCrates الأساسية

- [`crates/iroha`](./crates/iroha): مكتبة العميل.
- [`crates/irohad`](./crates/irohad): الملفات التنفيذية للـpeer daemon.
- [`crates/iroha_cli`](./crates/iroha_cli): الـCLI المرجعي.
- [`crates/iroha_core`](./crates/iroha_core): محرّك السجل/التنفيذ الأساسي.
- [`crates/iroha_config`](./crates/iroha_config): نموذج إعدادات مُنمَّط.
- [`crates/iroha_data_model`](./crates/iroha_data_model): نموذج البيانات المرجعي.
- [`crates/iroha_crypto`](./crates/iroha_crypto): الأوليّات التشفيرية.
- [`crates/norito`](./crates/norito): مرمّز تسلسل حتمي.
- [`crates/ivm`](./crates/ivm): Iroha Virtual Machine.
- [`crates/iroha_kagami`](./crates/iroha_kagami): أدوات المفاتيح/التكوين/الـgenesis.

## خريطة التوثيق

- فهرس التوثيق الرئيسي: [`docs/README.md`](./docs/README.md)
- الـgenesis: [`docs/genesis.md`](./docs/genesis.md)
- الإجماع (Sumeragi): [`docs/source/sumeragi.md`](./docs/source/sumeragi.md)
- مسار المعاملات: [`docs/source/pipeline.md`](./docs/source/pipeline.md)
- تفاصيل P2P: [`docs/source/p2p.md`](./docs/source/p2p.md)
- نداءات نظام IVM: [`docs/source/ivm_syscalls.md`](./docs/source/ivm_syscalls.md)
- قواعد Kotodama: [`docs/source/kotodama_grammar.md`](./docs/source/kotodama_grammar.md)
- صيغة Norito على السلك: [`norito.md`](./norito.md)
- متابعة العمل الحالي: [`status.md`](./status.md)، [`roadmap.md`](./roadmap.md)

## الترجمات

نظرة عامة باليابانية: [`README.ja.md`](./README.ja.md)

نظرات عامة أخرى:
[`README.he.md`](./README.he.md)، [`README.es.md`](./README.es.md)، [`README.pt.md`](./README.pt.md)، [`README.fr.md`](./README.fr.md)، [`README.ru.md`](./README.ru.md)، [`README.ar.md`](./README.ar.md)، [`README.ur.md`](./README.ur.md)

سير عمل الترجمة: [`docs/i18n/README.md`](./docs/i18n/README.md)

## المساهمة والمساعدة

- دليل المساهمة: [`CONTRIBUTING.md`](./CONTRIBUTING.md)
- قنوات المجتمع/الدعم: [`CONTRIBUTING.md#contact`](./CONTRIBUTING.md#contact)

## الترخيص

Iroha مرخّص بموجب Apache-2.0. راجع [`LICENSE`](./LICENSE).

التوثيق مرخّص بموجب CC-BY-4.0: http://creativecommons.org/licenses/by/4.0

</div>
