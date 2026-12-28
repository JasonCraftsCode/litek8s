# Comprobaciones de permisos de inventario

[English](README.md) · [Preparación del sitio](../deploy/README.es.md) · [Contrato de decisión](../../../docs/es/specs/17-actor-extensions.md)

El coordinador sintético de `shop-8` usa de forma predeterminada el catálogo integrado de CEL Policy YAML. Con un diario nuevo, `"engine": "cedar"` selecciona las políticas equivalentes de Cedar. Ninguna de estas opciones abre conexiones con proveedores.

## Configurar un catálogo revisado

Copie [starter.json](starter.json) junto a la configuración del coordinador y sustituya `engine` por este campo.

```json
{"policyConfig":{"catalog":"starter.json","providers":[]}}
```

Ejecute `litek8s-actors preflight --config coordinator.json` y compare el resumen y la revisión con los de `GET /v1alpha1/integrations`. Las rutas se resuelven desde el archivo de configuración del coordinador. Mantenga una sola asignación para cada comprobación y tipo de sujeto. El [esquema de los padres](../contract/17-warehouse-input.schema.json) y el [esquema de derechos](inventory-rights-v1alpha1.schema.json) cubren el inventario sintético. Esta versión vincula las comprobaciones a la capacidad de reserva. La propuesta aprobada y el conector distinguen por separado la consulta, la reserva y la función para pedidos propios.

La autoridad local `cel` acepta `cel-policy-yaml` o `cel-expression`. Las reglas admiten variables locales de evaluación diferida y coincidencias ordenadas. La última salida debe ser incondicional. Cada salida debe ser una expresión booleana. Se admiten comparaciones, pertenencia, listas, lógica booleana, condicionales, resta, multiplicación, división y resto de enteros, `size`, `startsWith`, `endsWith` y `contains`. Los límites son 16 KiB por política, 1 KiB por expresión, 512 nodos sintácticos y 4096 unidades de ejecución. La autoridad `cedar` acepta `cedar-text` o un conjunto serializado de políticas `cedar-json` en la cadena `source`. El coordinador valida ambos formatos con el [esquema de Cedar](inventory.cedarschema). Cualquier diagnóstico de error bloquea la comprobación.

La inscripción inicial fija el resumen del catálogo. Para las asignaciones externas, llame a `Catalog::bind_endpoints` con los valores de `HttpProvider::binding_digest` para incluir el origen, las autoridades de certificación y el certificado público del cliente. El coordinador aplica estas vinculaciones automáticamente. El reinicio con un archivo modificado falla. La biblioteca permite la [comparación en paralelo y la revisión](../src/policy/catalog.rs) mediante `Change::preview` y la [activación transaccional](../src/store/mod.rs) mediante `Site::activate_policy`. Un revisor independiente autorizado por las reglas vigentes debe aprobar el resumen. Use la [API de gobernanza](GOVERNANCE.es.md) para revisar un catálogo nativo nuevo. Conserve el archivo original al reiniciar. El diario mantiene el catálogo aprobado. La reversión requiere otra revisión aprobada.

## Sustituir una comprobación

Para un diario de prueba nuevo, cambie solo el campo `binding` de `parentWarehouseAccess` para `service` en una copia llamada `trial.json`.

```json
{"authority":"external","configRef":"stock","evaluatorVersion":"1"}
```

El campo correspondiente del coordinador fija el servicio autorizado y la credencial del cliente. Use una cadena de certificados y una clave privada en formato PEM dedicadas a este proveedor. Las reglas de red predeterminadas impiden las conexiones salientes del coordinador. Para probarlo en el sitio hace falta una ruta revisada por separado hacia el proveedor concreto.

```json
{
  "policyConfig": {
    "catalog": "trial.json",
    "providers": [{
      "configRef": "stock", "evaluatorVersion": "1",
      "origin": "https://policy.example:8443",
      "ca": "stock-ca.pem", "identity": "stock-client.pem",
      "checks": ["parentWarehouseAccess"]
    }]
  }
}
```

La comprobación previa y el arranque usan TLS 1.3 con autenticación mutua para `GET /capabilities`. El [adaptador privado](../src/policy/provider.rs) espera `version` con valor `v1alpha1`, `tenant` con valor `shop-8`, `action` con valor `inventory.reserve@1`, la versión fijada en `evaluatorVersion` y las comprobaciones requeridas en `checks`. El proveedor debe superar las pruebas de calificación del sitio antes de que el operador añada esta entrada.

`POST /evaluate` recibe la entrada verificada de la comprobación, su resumen y las pruebas de revisión. Devuelva un [ProviderReply](../src/policy/catalog.rs) con la misma versión, resumen, versión del evaluador y revisión de política, además del vencimiento en segundos Unix y el [resultado normalizado](../contract/17-policy-result.schema.json). Un resultado `false` sin clasificar deniega el acceso e impide el patrocinio. Cada llamada tiene un límite de dos segundos y una respuesta máxima de 16 KiB, sin redirecciones ni reintentos. Las respuestas caducan en un máximo de 30 segundos. El coordinador comprueba de nuevo la entrada completa, el catálogo y la revisión de los hechos dentro de la transacción del diario. La ausencia o caducidad de las pruebas bloquea la autorización. La [prueba en un proceso independiente](../src/policy/replacement.rs) usa credenciales desechables.

## Comparar dos catálogos locales sin conexión

Ejecute el [ejemplo de solo lectura](../examples/policy-shadow.rs) desde la raíz del repositorio.

```sh
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml --example policy-shadow
```

La ejecución predeterminada compara el catálogo inicial de CEL con Cedar y recompila las reglas originales con una revisión posterior para comprobar la reversión. Para proporcionar dos archivos locales, añada `-- --current old.json --candidate new.json`. La propuesta debe tener una revisión superior. El informe incluye los resúmenes de las fuentes, los cambios de revisores, la cobertura y las diferencias para 228 entradas sintéticas en 19 asignaciones. El proceso devuelve un error si cambia una decisión o un motivo, si un resultado no está disponible o si falla la comprobación de reversión. Examine los cambios de revisores por separado. La coincidencia de las pruebas no demuestra que todas las entradas se comporten igual.

La comparación rechaza asignaciones externas y no abre ningún diario. Su resultado no otorga autoridad. Para activar una revisión siguen haciendo falta personas autenticadas de forma independiente y un cambio revisado.

## Medir ambos catálogos nativos

Ejecute la [prueba local](../examples/policy-bench.rs) desde la raíz del repositorio. Requiere una compilación de producción en macOS o Linux. Las pruebas también cubren respuestas incorrectas, datos incompletos, consultas entre inquilinos y el lector de memoria de Linux.

```sh
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --example policy-bench
dev/cargo run --locked --release --manifest-path extensions/actors/Cargo.toml --example policy-bench
```

Cada proceso carga primero CEL Policy YAML y después Cedar en texto, ambos en la revisión 27. Cada carga parte de JSON compacto en memoria e incluye el análisis, la validación del catálogo y del esquema, el cálculo del resumen y la compilación. `firstLoadNs` registra la primera compilación de cada motor en ese proceso. `reloadNs` cubre 30 compilaciones nuevas del catálogo. Ambas medidas excluyen el acceso a archivos, la generación de JSON y el arranque del ejecutable.

La prueba comprueba una autorización y una denegación para cada una de las 19 combinaciones de comprobación y tipo de sujeto. Verifica el resultado previsto, el motivo y los metadatos de la asignación de manera independiente para cada motor. Una discrepancia o una respuesta no disponible hace fallar la ejecución. Tras una ronda de calentamiento, mantiene los dos catálogos en memoria y mide el proceso cada segundo durante cinco segundos. Añada `-- --idle-seconds 300` para medir durante cinco minutos. Linux requiere RSS y PSS de `/proc/self/smaps_rollup`. macOS obtiene RSS de `ps` y deja PSS en nulo.

`evaluationNs` cubre 200 rondas por catálogo, con 3.800 autorizaciones y 3.800 denegaciones. El tiempo incluye la resolución de la asignación, la validación de entradas, la evaluación nativa y la construcción del registro de decisión. La creación de entradas y la verificación de respuestas quedan fuera del intervalo. Los percentiles usan el rango más próximo. No intervienen proveedores, diario, coordinador, cargas de trabajo ni red.

### Muestra en macOS arm64

Las [tres ejecuciones de producción](native-inventory-macos-arm64.json) en un Apple M4 Max compartido dieron las siguientes medianas de las estadísticas de cada ejecución. Todos los valores de la tabla están en microsegundos.

| Catálogo | Primera carga | Recarga p50 | Comprobación p50 | Comprobación p95 | Comprobación p99 |
| --- | ---: | ---: | ---: | ---: | ---: |
| CEL Policy YAML | 631,875 | 141,083 | 5,208 | 5,459 | 6,625 |
| Cedar en texto | 3.205,958 | 349,458 | 53,417 | 57,958 | 72,209 |

La mediana del RSS en reposo con ambos catálogos cargados fue de 14.768 KiB. El equipo ejecutaba otras compilaciones. El p95 de Cedar osciló entre 56,333 y 137,542 µs y una comprobación duró 45,108 ms. Estas muestras breves solo caracterizan el proceso de ejemplo. La capacidad de todo el sitio, la PSS en Linux y la latencia de autorización con confirmación en el diario requieren mediciones independientes.
