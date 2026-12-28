# Prueba privada de Helm 4

[English](README.md) · [Configuración del sitio](../README.es.md)

El adaptador opcional del host gestiona una sola instalación de `actor-setting` elegida por el administrador. Admite el chart incluido, un ConfigMap privado, el archivo de valores aprobado y ocho Secrets de historial con nombres fijos. Rechaza hooks, otras plantillas, historiales inesperados y escrituras fuera de ese ámbito. Úsalo solo con un ajuste sin compartir, un responsable independiente y una política de admisión activa. Déjalo deshabilitado en sitios incompatibles. Ni el coordinador ni el ejecutor reciben credenciales de Helm.

## Comprobación local

Usa Python 3.9 o posterior con TLS 1.3, OpenSSL y el binario de Helm 4.0.0 de un archivo verificado. `HELM` es la ruta absoluta del binario y `PIN` su SHA-256 comprobado de forma independiente. El resumen del archivo de Linux amd64 es `c77e9e7c1cc96e066bd240d190d1beed9a6b08060b2043ef0862c4f865eca08f`. Ejecuta desde la raíz del repositorio.

```sh
dev/cargo build --locked --manifest-path extensions/actors/Cargo.toml --bin helm-adapter
cd extensions/actors
ADAPTER="$PWD/target/debug/helm-adapter"
python3 -IB tests/site/helm_plan.py --binary "$HELM" --sha256 "$PIN"
python3 -IB tests/site/helm_trial.py --binary "$HELM" --sha256 "$PIN" --adapter "$ADAPTER"
```

Helm usa una API local desechable con kubeconfig nuevo, sin complementos y con una instantánea privada exacta. La segunda prueba ejecuta además el binario contra almacenamiento simulado con mTLS. Comprueba firmas independientes, escrituras por nombre, versiones obsoletas, sustitución de instalación y espacio de nombres, aislamiento, retirada y una respuesta perdida. Las pruebas locales no acreditan la admisión del clúster.

## Clúster desechable

Usa únicamente un entorno de un servidor con RBAC activo, API local TLS 1.3 y kubeconfig, contexto y UID de clúster comprobados por separado. Reserva `actors-jobs` para el ejecutor. Crea un espacio vacío `actors-helm-trial` con la etiqueta `actors.litek8s.dev/trial=helm-v4`. Registra ambos UID de forma independiente. Detén los demás reconciliadores y evita que las cargas usen el ajuste. Instala `west` directamente antes de iniciar la extensión y `east` después. Usa los mismos parámetros en ambos casos y sustituye `RELEASE` por el nombre.

```sh
"$HELM" install "$RELEASE" "$PWD/deploy/helm/chart" --namespace actors-helm-trial \
  --kubeconfig "$FIXTURE_CONFIG" --kube-context "$FIXTURE_CONTEXT" --server-side=false \
  --no-hooks --set private=synthetic-test-value-never-export
"$ADAPTER" render --namespace actors-helm-trial --release west --runner-namespace actors-jobs > "$PLAN"
```

Revisa el plan e instálalo una vez mediante `kubectl create -f "$PLAN"` en el entorno fijado. Evita la aplicación desde el cliente. Los Secrets reservados deben estar vacíos y sin anotaciones ni etiquetas de propietario. Aprovisiona un certificado de cliente independiente con CN `actor-helm.actors-helm-trial.west` y sin grupos privilegiados. Concatena certificado y clave en un PEM privado. Asigna a `INSTALLATION` el UID del Secret `sh.helm.release.v1.west.v1`, un punto literal y el UID del ConfigMap `west-setting`. Usa rutas absolutas y un directorio de estado privado nuevo.

La siguiente prueba **modifica west**. Ejecútala solo tras confirmar el control exclusivo, un entorno dedicado sin consumidores y la ausencia de otros escritores o mutaciones en admisión. Exige una denegación real de admisión antes de emitir un traspaso sintético. Comprueba permisos de actores y adaptador, actualiza, revierte y retira el permiso con una desinstalación en cola. Mantiene activa la instalación y conserva el registro del operador. Crea claves de prueba desechables. Nunca las reutilices en otro sitio.

```sh
python3 -IB tests/site/helm_live.py --kubeconfig "$FIXTURE_CONFIG" --context "$FIXTURE_CONTEXT" \
  --cluster-uid "$CLUSTER_UID" --namespace-uid "$APP_UID" --runner-uid "$JOBS_UID" \
  --installation-uid "$INSTALLATION" --exclusive-fixture actors-helm-trial \
  --identity "$WRITER_PEM" --ca "$API_CA" --state "$NEW_STATE" \
  --binary "$HELM" --sha256 "$PIN" --adapter "$ADAPTER"
```

## Límites del host

Mantén el binario, el auxiliar, el chart, Python, las credenciales, la configuración y el registro bajo control del operador. Limita el host a un escritor y un registro por instalación. La [prueba real](../../tests/site/helm_live.py) genera la configuración exacta. El comando local `admin --config FILE --request FILE` acepta `{"audit":{}}`, `{"fence":{}}` o un objeto `set` con concesión y motivo. Restringe este acceso. La interfaz del actor solo puede pasar un archivo con token firmado a `actor --config FILE --token FILE`. Debe fijar la ruta de configuración y devolver solo la respuesta depurada. Nunca concedas acceso al intérprete de órdenes ni a los archivos del host.

Usa conjuntos de claves ES256 sin solapamiento para la política y el responsable. La [prueba privada](../../tests/site/helm_trial.py) muestra los campos y las firmas completos. Los tokens requieren `allow=true`, emisor `litek8s.dev/helm-policy` o `litek8s.dev/helm-owner`, audiencia única `litek8s.dev/actors/helm-adapter`, emisión, activación y caducidad en un máximo de 120 segundos. El responsable vincula el traspaso exacto y acredita el cese del escritor previo, el uso privado y la admisión probada. La política vincula identidad, inquilino, instalación y revisión de la concesión. El envío exige también el resumen exacto de la vista previa, operación, revisión y un identificador nuevo de aprobación. La retirada deja una marca persistente. Concilia los efectos ya emitidos antes de restablecer otro escritor.

El ejecutor nunca reenvía las solicitudes de Helm. Verifica todo el plan privado y solo actualiza o elimina comprobando UID y versión del recurso. Guarda la revisión pendiente antes del cambio. Una escritura fallida o incierta mantiene el bloqueo del registro. No repitas el envío, borres el registro ni retires la protección. Mantén la instalación inaccesible hasta que un administrador verifique el estado final y lo concilie mediante la [interfaz de recibos del ejecutor](../../src/helm/lifecycle.rs). No hay recuperación automática de escrituras parciales. Retira el entorno desechable después de recoger las pruebas.
