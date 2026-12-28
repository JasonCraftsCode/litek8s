# Plataformas

| | clusters de desarrollo | servidor / nodo (`apiserver`, `agent`) | binario de release |
|---|---|---|---|
| **macOS, Apple silicon** (13+) | sí, en una VM (Virtualization.framework) | solo para desarrollo (runtime de Docker) | `darwin-arm64`, con el guest de la VM incluido |
| **Linux x86_64 / aarch64, rootless** | sí, sandbox con user namespaces (kernel ≥ 5.11, cgroup v2) | – | `linux-x86_64`, `linux-aarch64` (estáticos) |
| **Linux, root con crun** | sí | sí: la configuración prevista para servidores y nodos | los mismos |
| macOS Intel, Windows nativo | no | no | – |
| Windows Server 2025, WSL 2 | probado como root de Linux | prueba básica en un nodo | `linux-x86_64` |
| FreeBSD 15.2, ABI de Linux | bloqueado | solo API con `--no-node` | `linux-x86_64` |

Probado en Ubuntu 24.04 (arm64 y x86_64) y en macOS reciente sobre Apple
silicon. Ubuntu ≥ 23.10 necesita `sudo "$(command -v litek8s)" dev setup` una
vez (AppArmor y user namespaces sin privilegios).

El 26 de diciembre de 2026 se probó la versión 0.2.29 de Linux en dos máquinas virtuales x86_64 desechables en Fedora. Windows Server 2025 Datacenter Evaluation, compilación 26100.1742, usó WSL 3.0.5.0, Ubuntu 24.04.5 y el kernel `6.18.58.1-microsoft-standard-WSL2`. Funcionaron la CLI, la comprobación autenticada de disponibilidad y las operaciones con ConfigMap. El Node llegó a Ready. Un Pod de BusyBox llegó a Running sin reinicios y registró `WSL-POD-OK`. La prueba solo cubre contenedores de Linux en WSL 2.

En FreeBSD 15.2-RELEASE la compatibilidad con Linux permitió ejecutar la CLI y la API. Un ConfigMap persistió al reiniciar el servidor. El clúster de desarrollo quedó bloqueado por requisitos previos, entre ellos cgroup v2. Queda por comprobar el funcionamiento de workers y Pods. Consulta la [validación de la especificación 16](spec16-qualification.md).
