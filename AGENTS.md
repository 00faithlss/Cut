# Notas de versión de Cut

## Elegir la versión antes de trabajar

Antes de empezar cambios para una actualización y antes de compilar un instalador, actualizar las etiquetas del remoto con `git fetch origin --tags` y comprobar la última versión publicada en GitHub. Nunca trabajar sobre el número de una versión ya publicada ni reutilizarlo para un instalador nuevo. Si no se puede verificar el estado remoto, resolverlo antes de elegir el número.

Si ya hay una versión en desarrollo superior a la publicada, agrupar en ella los cambios del mismo ciclo. Para correcciones y mejoras pequeñas, incrementar el parche (0.6.3 → 0.6.4). Para funciones importantes o cambios amplios, incrementar la versión menor y reiniciar el parche (0.6.4 → 0.7.0). Reservar la versión mayor para cambios incompatibles o un hito acordado. Respetar el número que indique el usuario siempre que esté libre.

Usar `scripts/set-version.ps1 -Version X.Y.Z` para actualizar Cargo.toml y Cargo.lock. Abrir una sección nueva en el changelog y mostrar en la app solo los cambios desde la última publicación. Comprobar que el nombre y los metadatos del instalador coincidan con la nueva versión.

## Escribir textos de la app

Todo texto que ve el usuario va en español e inglés, en el mismo lugar donde se usa: `tr!("es", "en")` para un texto fijo, `trf!` si lleva valores y `lang::text` en constantes. Los números con decimales pasan por `lang::decimal`. Los registros se escriben solo en español.

## Redactar las novedades

Cada actualización mantiene el estilo de Novedades: título breve y una frase clara por cambio, en español y orientada al usuario. Destacar funciones y correcciones relevantes; omitir arquitectura, dependencias, resultados de tests y detalles internos. Evitar promesas absolutas.

Ordenar las novedades de cada versión de mayor a menor impacto para el usuario. Dar prioridad a las correcciones que evitan perder grabaciones o audio y a las funciones principales. Dejar los ajustes menores para el final. Al añadir un cambio, revisar su posición en el conjunto. Mantener el mismo orden en GitHub y en Novedades. En la presentación, ordenar cada grupo según el cambio más importante que incluya.

El mismo changelog que se publica en GitHub se aplica en la app. Cada cambio en las notas actualiza a la vez estos tres lugares, sin dejar ninguno para después:

- La primera sección de CHANGELOG.md, que es la que usan las notas de GitHub, sin listas automáticas de commits.
- La lista de Novedades, `ITEMS` en src/native_ui/overlays.rs, con los mismos títulos y textos, más su versión en inglés.
- La presentación que se abre al actualizar, `STEPS` en src/native_ui/tour.rs. Puede agrupar varios cambios en un paso, pero debe cubrir todos los de la versión. También va en los dos idiomas.

Mantener el historial de versiones anteriores.

No añadir material de pruebas, conceptos o salidas de asistentes al repositorio. Conservar .git, .github y .cargo; assets/licenses contiene las licencias necesarias para el instalador.
